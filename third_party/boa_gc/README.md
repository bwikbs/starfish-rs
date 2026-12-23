# boa_gc 0.22.0, patched

A copy of the published crate (Unlicense OR MIT, <https://github.com/boa-dev/boa>)
without its tests, used through `[patch.crates-io]` in the workspace's
`Cargo.toml`. The change is marked `// starfish:`.

- Speed only: a collection runs when 4 MB (upstream 1 MB) are in use, then at twice
  (upstream 1.4 times) what the last one left (`GcConfig::default`). There is no
  way to set that from outside. A page with 10,000 elements and 200,000 events spent
  26 % of its time in the collector, now 17 %.

When Boa is updated: drop this directory if the numbers can be set, or if upstream
chose others.
