// SPDX-License-Identifier: MIT OR Apache-2.0
use serde::{Deserialize, Serialize};
use weft_model::types::{Family, Identity, LogicalType, Span};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Field<F = Family> {
    pub scan: String,
    pub identity: Identity,
    #[serde(rename = "type")]
    pub logical_type: LogicalType<F>,
    pub span: Span,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Value<F = Family> {
    Literal {
        value: String,
        #[serde(rename = "type")]
        logical_type: LogicalType<F>,
        span: Span,
    },
    Parameter {
        name: String,
        value: String,
        #[serde(rename = "type")]
        logical_type: LogicalType<F>,
        span: Span,
    },
    Field {
        field: Field<F>,
    },
}
impl<F> Value<F> {
    pub fn logical_type(&self) -> &LogicalType<F> {
        match self {
            Self::Literal { logical_type, .. } | Self::Parameter { logical_type, .. } => logical_type,
            Self::Field { field } => &field.logical_type,
        }
    }
}
