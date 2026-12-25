// SPDX-License-Identifier: MIT OR Apache-2.0
use super::Result;
use crate::raw_read::Binding;
use sqlparser::ast::{
    AccessExpr, Distinct, Expr, FunctionArg, FunctionArgExpr, FunctionArguments, GroupByExpr, Ident,
    JoinConstraint, JoinOperator, ObjectName, ObjectNamePart, OrderByKind, Query, Select, SelectItem,
    SelectItemQualifiedWildcardKind, SetExpr, TableAlias, TableFactor, TableWithJoins, TrimWhereField, Visit,
    Visitor,
};
use std::{collections::BTreeMap, ops::ControlFlow};

const UNRESOLVED: &str = "query column is not a pinned column of a relation in scope";
const MAX_SELECT_COLUMNS: usize = 1664;
const MAX_JOIN_COLUMNS: usize = 32767;

type Columns = Vec<Option<String>>;

struct Entry {
    name: Option<String>,
    columns: Columns,
    covers_table: bool,
}

#[derive(Default)]
struct Relations {
    entries: Vec<Entry>,
    columns: Columns,
    native_from: Option<usize>,
}
impl Relations {
    fn one(entry: Entry, native_from: Option<usize>) -> Self {
        Self { columns: entry.columns.clone(), entries: vec![entry], native_from }
    }
    fn covers_table(&self) -> bool {
        self.entries.iter().any(|entry| entry.covers_table)
    }
    fn join(&mut self, right: Self, using: Columns) -> Result<()> {
        if self.columns.len() + right.columns.len() > MAX_JOIN_COLUMNS {
            return Err("query join columns exceed PostgreSQL capacity");
        }
        let kept = |columns: &[Option<String>]| columns.iter().filter(|column| !using.contains(column)).count();
        self.native_from = match (self.native_from, right.native_from) {
            (Some(start), _) => Some(using.len() + kept(&self.columns[..start])),
            (None, Some(start)) => Some(using.len() + kept(&self.columns) + kept(&right.columns[..start])),
            (None, None) => None,
        };
        if using.is_empty() {
            self.columns.extend(right.columns);
        } else {
            let left = std::mem::take(&mut self.columns);
            let rest = left.into_iter().chain(right.columns).filter(|column| !using.contains(column)).collect::<Vec<_>>();
            self.columns = using.into_iter().chain(rest).collect();
        }
        self.entries.extend(right.entries);
        Ok(())
    }
}

struct Scope<'a> {
    entries: &'a [Entry],
    parent: Option<&'a Scope<'a>>,
}
impl Scope<'_> {
    fn entry(&self, name: &str) -> Result<&Entry> {
        match (self.entries.iter().find(|entry| entry.name.as_deref() == Some(name)), self.parent) {
            (Some(entry), _) => Ok(entry),
            (None, Some(parent)) => parent.entry(name),
            (None, None) => Err(UNRESOLVED),
        }
    }
    fn has_column(&self, name: &str) -> bool {
        self.entries.iter().any(|entry| has(&entry.columns, name))
            || self.parent.is_some_and(|parent| parent.has_column(name))
    }
    fn resolve(&self, path: &[Ident]) -> Result<()> {
        let found = match path {
            [column] => self.has_column(&canon(column)),
            [relation, column] => has(&self.entry(&canon(relation))?.columns, &canon(column)),
            _ => false,
        };
        if found { Ok(()) } else { Err(UNRESOLVED) }
    }
}

fn canon(ident: &Ident) -> String {
    if ident.quote_style.is_some() { ident.value.clone() } else { ident.value.to_ascii_lowercase() }
}
fn has(columns: &Columns, name: &str) -> bool {
    columns.iter().any(|column| column.as_deref() == Some(name))
}
fn single_name(name: &ObjectName) -> Result<String> {
    match name.0.as_slice() {
        [ObjectNamePart::Identifier(ident)] => Ok(canon(ident)),
        _ => Err(UNRESOLVED),
    }
}
fn rename(columns: &mut Columns, alias: &TableAlias) {
    for (column, renamed) in columns.iter_mut().zip(&alias.columns) {
        *column = Some(canon(&renamed.name));
    }
}
fn unparenthesized(mut expr: &Expr) -> &Expr {
    while let Expr::Nested(inner) = expr { expr = inner; }
    expr
}
fn implicit_name(expr: &Expr) -> Option<String> {
    match expr {
        Expr::Identifier(ident) => Some(canon(ident)),
        Expr::CompoundIdentifier(parts) => parts.last().map(canon),
        Expr::CompoundFieldAccess { access_chain, .. } => access_chain.iter().rev().find_map(|access| match access {
            AccessExpr::Dot(Expr::Identifier(label)) => Some(canon(label)),
            _ => None,
        }),
        Expr::Function(function) => function.name.0.last()?.as_ident().map(canon),
        Expr::Nested(inner) | Expr::Cast { expr: inner, .. } | Expr::Collate { expr: inner, .. } => implicit_name(inner),
        Expr::AtTimeZone { .. } => Some("timezone".into()),
        Expr::Ceil { .. } => Some("ceil".into()),
        Expr::Extract { .. } => Some("extract".into()),
        Expr::Floor { .. } => Some("floor".into()),
        Expr::Overlay { .. } => Some("overlay".into()),
        Expr::Position { .. } => Some("position".into()),
        Expr::Substring { shorthand, .. } => Some(if *shorthand { "substr" } else { "substring" }.into()),
        Expr::Trim { trim_where, .. } => Some(match trim_where {
            Some(TrimWhereField::Leading) => "ltrim",
            Some(TrimWhereField::Trailing) => "rtrim",
            Some(TrimWhereField::Both) | None => "btrim",
        }.into()),
        _ => None,
    }
}

pub(super) fn check(query: &Query, binding: &Binding, positions: &BTreeMap<String, usize>) -> Result<()> {
    Resolver { binding, positions, ctes: BTreeMap::new() }.query(query, None).map(drop)
}

struct Resolver<'a> {
    binding: &'a Binding,
    positions: &'a BTreeMap<String, usize>,
    ctes: BTreeMap<String, Vec<Columns>>,
}
impl Resolver<'_> {
    fn query(&mut self, query: &Query, outer: Option<&Scope>) -> Result<Columns> {
        let ctes = query.with.as_ref().map_or(&[][..], |with| &with.cte_tables);
        for cte in ctes {
            let mut columns = self.query(&cte.query, outer)?;
            rename(&mut columns, &cte.alias);
            self.ctes.entry(canon(&cte.alias.name)).or_default().push(columns);
        }
        let SetExpr::Select(select) = query.body.as_ref() else {
            return Err("query relation/query modifier outside read profile");
        };
        let mut from = Relations::default();
        for item in &select.from {
            let left = Scope { entries: &from.entries, parent: outer };
            let relations = self.joins(item, &left, outer)?;
            from.join(relations, vec![])?;
        }
        let scope = Scope { entries: &from.entries, parent: outer };
        let outputs = self.select(select, &from, &scope)?;
        if let Some(OrderByKind::Expressions(items)) = query.order_by.as_ref().map(|order| &order.kind) {
            self.items(items.iter().map(|item| &item.expr), &scope, &outputs)?;
        }
        self.expressions(&query.limit_clause, &scope)?;
        for cte in ctes {
            self.ctes.get_mut(&canon(&cte.alias.name)).and_then(Vec::pop);
        }
        Ok(outputs)
    }

    fn joins(&mut self, item: &TableWithJoins, left: &Scope, outer: Option<&Scope>) -> Result<Relations> {
        let mut from = self.factor(&item.relation, left, outer)?;
        for join in &item.joins {
            let right = self.factor(&join.relation, &Scope { entries: &from.entries, parent: Some(left) }, outer)?;
            let constraint = match &join.join_operator {
                JoinOperator::Join(constraint) | JoinOperator::Inner(constraint)
                | JoinOperator::Left(constraint) | JoinOperator::LeftOuter(constraint)
                | JoinOperator::Right(constraint) | JoinOperator::RightOuter(constraint)
                | JoinOperator::FullOuter(constraint) | JoinOperator::CrossJoin(constraint) => constraint,
                _ => return Err("query relation/query modifier outside read profile"),
            };
            let mut using = vec![];
            match constraint {
                JoinConstraint::Using(names) => for name in names {
                    let name = single_name(name)?;
                    if !has(&from.columns, &name) || !has(&right.columns, &name) { return Err(UNRESOLVED); }
                    using.push(Some(name));
                },
                JoinConstraint::Natural => return Err(UNRESOLVED),
                JoinConstraint::On(_) | JoinConstraint::None => {}
            }
            from.join(right, using)?;
            self.expressions(constraint, &Scope { entries: &from.entries, parent: outer })?;
        }
        Ok(from)
    }

    fn factor(&mut self, factor: &TableFactor, left: &Scope, outer: Option<&Scope>) -> Result<Relations> {
        let (name, mut columns, covers_table, native_from, alias) = match factor {
            TableFactor::Table { name, alias, .. } => {
                let relation = name.0.last().and_then(ObjectNamePart::as_ident).map(canon).ok_or(UNRESOLVED)?;
                let cte = self.ctes.get(&relation).and_then(|columns| columns.last()).filter(|_| name.0.len() == 1);
                let covers_table = cte.is_none();
                let (columns, native_from) = match cte {
                    Some(columns) => (columns.clone(), None),
                    None => {
                        let pinned = &self.positions.get(&relation).and_then(|index| self.binding.tables.get(*index))
                            .ok_or("query relation native mapping absent")?.columns;
                        (pinned.iter().map(|column| Some(column.logical.clone())).collect(),
                         (pinned.iter().all(|column| column.logical == column.native)
                             && alias.as_ref().is_none_or(|alias| alias.columns.is_empty())).then_some(0))
                    }
                };
                (Some(relation), columns, covers_table, native_from, alias)
            }
            TableFactor::Derived { lateral, subquery, alias, sample: None } => {
                (None, self.query(subquery, if *lateral { Some(left) } else { outer })?, false, None, alias)
            }
            TableFactor::NestedJoin { table_with_joins, alias } => {
                let from = self.joins(table_with_joins, left, outer)?;
                let covers_table = from.covers_table();
                match alias {
                    None => return Ok(from),
                    Some(alias) if from.native_from.is_some_and(|start| alias.columns.len() > start) => return Err(UNRESOLVED),
                    Some(_) => (None, from.columns, covers_table, from.native_from, alias),
                }
            }
            _ => return Err("query relation/query modifier outside read profile"),
        };
        if let Some(alias) = alias { rename(&mut columns, alias); }
        let name = alias.as_ref().map(|alias| canon(&alias.name)).or(name);
        Ok(Relations::one(Entry { name, columns, covers_table }, native_from))
    }

    fn select(&mut self, select: &Select, from: &Relations, scope: &Scope) -> Result<Columns> {
        let mut outputs = vec![];
        for item in &select.projection {
            match item {
                SelectItem::UnnamedExpr(expr) => outputs.push(implicit_name(expr)),
                SelectItem::ExprWithAlias { alias, .. } => outputs.push(Some(canon(alias))),
                SelectItem::Wildcard(_) if !from.covers_table() => outputs.extend(from.columns.iter().cloned()),
                SelectItem::QualifiedWildcard(SelectItemQualifiedWildcardKind::ObjectName(name), _) => {
                    let entry = scope.entry(&single_name(name)?)?;
                    if entry.covers_table { return Err(UNRESOLVED); }
                    outputs.extend(entry.columns.iter().cloned());
                }
                _ => return Err(UNRESOLVED),
            }
            if outputs.len() > MAX_SELECT_COLUMNS { return Err("query SELECT columns exceed PostgreSQL capacity"); }
        }
        self.expressions(&select.projection, scope)?;
        if let Some(Distinct::On(items)) = &select.distinct { self.items(items, scope, &outputs)?; }
        self.expressions(&select.selection, scope)?;
        match &select.group_by {
            GroupByExpr::Expressions(items, modifiers) => {
                for item in items {
                    match unparenthesized(item) {
                        Expr::GroupingSets(sets) | Expr::Cube(sets) | Expr::Rollup(sets) => {
                            self.items(sets.iter().flatten(), scope, &outputs)?;
                        }
                        Expr::Tuple(items) => self.items(items, scope, &outputs)?,
                        item => self.items([item], scope, &outputs)?,
                    }
                }
                self.expressions(modifiers, scope)?;
            }
            GroupByExpr::All(modifiers) => self.expressions(modifiers, scope)?,
        }
        self.expressions(&select.having, scope)?;
        self.expressions(&select.named_window, scope)?;
        Ok(outputs)
    }

    fn items<'e>(&mut self, items: impl IntoIterator<Item = &'e Expr>, scope: &Scope, outputs: &Columns) -> Result<()> {
        for item in items {
            if !matches!(unparenthesized(item), Expr::Identifier(name) if has(outputs, &canon(name))) { self.expressions(item, scope)?; }
        }
        Ok(())
    }

    fn expressions(&mut self, node: &impl Visit, scope: &Scope) -> Result<()> {
        match node.visit(&mut Expressions { resolver: self, scope, query_depth: 0, resolved: vec![] }) {
            ControlFlow::Break(reason) => Err(reason),
            ControlFlow::Continue(()) => Ok(()),
        }
    }
}

struct Expressions<'a, 'r> {
    resolver: &'a mut Resolver<'r>,
    scope: &'a Scope<'a>,
    query_depth: usize,
    resolved: Vec<*const Expr>,
}
impl Expressions<'_, '_> {
    fn expression(&mut self, expr: &Expr) -> Result<()> {
        if self.resolved.last().is_some_and(|resolved| std::ptr::eq(*resolved, expr)) {
            self.resolved.pop();
            return Ok(());
        }
        match expr {
            Expr::Identifier(name) => self.scope.resolve(std::slice::from_ref(name)),
            Expr::CompoundIdentifier(path) => self.scope.resolve(path),
            Expr::CompoundFieldAccess { root, access_chain } => {
                let subscripts = match (root.as_ref(), access_chain.as_slice()) {
                    (Expr::Identifier(relation), [AccessExpr::Dot(label @ Expr::Identifier(column)), rest @ ..]) => {
                        self.scope.resolve(&[relation.clone(), column.clone()])?;
                        self.resolved.extend([std::ptr::from_ref(label), std::ptr::from_ref(root.as_ref())]);
                        rest
                    }
                    (Expr::Nested(row), [AccessExpr::Dot(label @ Expr::Identifier(field)), rest @ ..])
                        if matches!(unparenthesized(row), Expr::Tuple(fields)
                            if (1..=fields.len()).any(|index| canon(field) == format!("f{index}"))) => {
                        self.resolved.push(label);
                        rest
                    }
                    (_, chain) => chain,
                };
                if subscripts.iter().any(|access| matches!(access, AccessExpr::Dot(_))) { Err(UNRESOLVED) } else { Ok(()) }
            }
            Expr::Function(function) => match &function.args {
                FunctionArguments::List(list) if list.args.iter().any(|arg| {
                    let (FunctionArg::Unnamed(value) | FunctionArg::Named { arg: value, .. } | FunctionArg::ExprNamed { arg: value, .. }) = arg;
                    matches!(value, FunctionArgExpr::QualifiedWildcard(_))
                }) => Err(UNRESOLVED),
                _ => Ok(()),
            },
            _ => Ok(()),
        }
    }
}
impl Visitor for Expressions<'_, '_> {
    type Break = &'static str;
    fn pre_visit_query(&mut self, query: &Query) -> ControlFlow<Self::Break> {
        if self.query_depth == 0 {
            if let Err(reason) = self.resolver.query(query, Some(self.scope)) { return ControlFlow::Break(reason); }
        }
        self.query_depth += 1;
        ControlFlow::Continue(())
    }
    fn post_visit_query(&mut self, _query: &Query) -> ControlFlow<Self::Break> {
        self.query_depth -= 1;
        ControlFlow::Continue(())
    }
    fn pre_visit_expr(&mut self, expr: &Expr) -> ControlFlow<Self::Break> {
        if self.query_depth > 0 { return ControlFlow::Continue(()); }
        match self.expression(expr) {
            Ok(()) => ControlFlow::Continue(()),
            Err(reason) => ControlFlow::Break(reason),
        }
    }
}
