# Roadmap

Direction, not commitments. Nothing here is claimed as supported until CI tests it.

- Keep the UMF tag current; the nightly `umf-latest` job tests the newest release.
- Broaden the generated read algebra beyond the current v6 to v8 shapes (more query
  forms, grouped and joined reads) with conformance cases for each.
- Security policy lowering for Truss reads (row and column authorization expressed in the plan).
- Ashlar/Databricks: execution-backed tests against a Databricks warehouse; today the
  backend is compile-only.
- Smaller and faster `cargo test --workspace`; move the slowest tests to nightly.
