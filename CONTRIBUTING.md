# Contributing

This repository holds the `wincrust` Plugin, which receives WIN telemetry over UDP or MQTT and feeds `seedcrust`. The WIN codec and ingestion live in [`win2sl`](https://github.com/kroniz-utab/win2sl).

The [CrustComP contributing guide](https://github.com/kroniz-utab/crustcomp/blob/development/CONTRIBUTING.md) and [Code of Conduct](https://github.com/kroniz-utab/crustcomp/blob/development/CODE_OF_CONDUCT.md) apply here. Report security problems privately: see [SECURITY.md](SECURITY.md).

Base your branch on `development` and run what CI runs:

```bash
python3 -I scripts/test_third_party_licenses.py
python3 -I scripts/test_release.py
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked --bin wincrust --test marketplace --test outage --test version -- \
  --skip stop_with_undeliverable_records_warns_with_the_loss_before_exit \
  --skip supervisor_restarts_wincrust_after_it_crashes
cargo deny check licenses
```

The other tests need `crustcomp` and `seedcrust` binaries; see [README.md](README.md). CI runs them in the `e2e` job against the released binaries.

## Provenance

Do not copy or translate GPL or AGPL source, including WIN_pkg and SeisComP. Adapting other third-party code needs prior approval, a compatible licence and its notices. List every source you or your AI tool consulted in the pull request, and update [PROVENANCE.md](PROVENANCE.md) when the origin of code changes.

Contributions are licensed under [Apache-2.0](LICENSE).
