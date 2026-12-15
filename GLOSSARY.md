# wincrust

wincrust is a CrustComP Plugin that receives live WIN telemetry and feeds it into `seedcrust`, so every consumer of `seedcrust` sees WIN stations like any other station. Platform terms (Plugin, Marketplace, Supervisor, Ringbuffer) and WIN terms (Channel ID, Second Block, Jitter Window) keep their meaning from the CrustComP, SeedCrust and win2sc glossaries.

## Language

**wincrust**:
The Plugin itself, and its installed name.
_Avoid_: crust-win, win plugin, win2sc plugin

**Receiver**:
One UDP port together with the Channel Maps that apply to it. A Channel ID is unique within a Receiver and may be reused in another.
_Avoid_: listener, input, source

**Channel Map**:
A `wincrust.map` file assigning each WIN Channel ID to a stream identity (network, station, location, channel). The network may be omitted, in which case the Default Network applies.
_Avoid_: channel table, ch file, win2sl.map

**Default Network**:
The network code given to Channel Map entries that do not state one. A network written in the Channel Map always wins.
_Avoid_: global network, fallback network

**Ingest FIFO**:
The named pipe through which wincrust hands miniSEED records to `seedcrust` for the Ringbuffer.
_Avoid_: upstream, chain
