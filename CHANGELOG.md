# Changelog

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

## [Unreleased]

## [0.1.0]

First stable release. `wincrust` is a CrustComP Plugin for Linux `x86_64` that receives live WIN telemetry over UDP, or from an MQTT broker where `raw2mq` publishes it, and feeds `seedcrust`. It takes the place of `recvt` and `mq2raw` on the receiving server.

### Added

- UDP Receivers with their own Channel Maps, time zone offset and bind address.
- MQTT Receivers (`mq2raw`) with TLS, client certificate and login.
- `max_wait_secs` to limit how long data waits before it is sent.
- A summary in the log every 60 seconds, with warnings for outages and lost data.
- `wincrust --version` (or `-V`) prints the version.
- The Plugin archive carries `LICENSE`, `NOTICE` and `THIRD-PARTY-LICENSES.txt`. The binary is static.

### Install

Install CrustComP and `seedcrust` first, then:

```bash
curl -fsSL https://raw.githubusercontent.com/kroniz-utab/crustcomp/stable/install.sh | bash
crustcomp plugin install seedcrust
crustcomp plugin install wincrust
```

Both come from the official catalog, which `crustcomp init` registers. This repository's own Marketplace, `https://github.com/kroniz-utab/wincrust/releases/latest/download`, also works.

Then configure it: see the [guide](https://github.com/kroniz-utab/wincrust/blob/v0.1.0/docs/guides/plugins/wincrust.md). The catalog is not signed.

### Coming from a 0.1.x nightly

1. Upgrade CrustComP and `seedcrust` to 0.1.0 first, following their release notes.
2. Check what can now stop `wincrust` or its data:
   - A WIN second stamped more than 60 seconds ahead of the server clock is now dropped and counted as `future`. If the sender's clock or `tz_offset` is wrong, that is all of its data.
   - The `ca_file`, `cert_file` and `key_file` of `mq2raw` are now checked at start. A file without a usable certificate or key stops `wincrust` from starting.
3. Upgrade. If `crustcomp marketplace list` does not show `official`, add it first:

   ```bash
   crustcomp marketplace add official https://raw.githubusercontent.com/kroniz-utab/crustcomp-plugins/main
   ```

   Then:

   ```bash
   crustcomp plugin upgrade wincrust@official
   crustcomp stop wincrust && crustcomp start wincrust
   ```

   If your version sorts above 0.1.0, or has a letter suffix such as `0.1.4b-nightly`, add `--allow-downgrade` to the upgrade once.

### Known limitations

- `kill -9` of `wincrust` loses about 10 seconds of UDP data per channel.
- `kill -9` of `seedcrust` can leave duplicate records in the archive; none are lost from it. Records already handed to `seedcrust` can be lost when it crashes, stops or restarts.
- The catalog is not signed.
