# Vendored UMF read-set schemas (development)

`read-sets-0.1.0.schema.json` and `fixture-read-set.schema.json` are copied from
UMF draft pull request 393, branch `easel/umf-read-sets-impl`, head
`1b19c92f9`, `spec/extensions/read-sets/`.

They are not part of a UMF release. Before merge, depend on a UMF release tag that
contains the read-set contract, replace the `umf-core` and `umf-core-wire`
development dependencies of `weft-postgresql` with that tag, and re-vendor from the tag.
