# com.impulse.core — Unity package

Unity bindings for a deterministic game core built on the impulse SDK.
One native library (the game core) behind a small C ABI (`sdk/imp_abi.h`);
this package is the managed side of that boundary.

## What it contains

| File | Role |
|---|---|
| `Runtime/ImpulseAbi.cs` | ABI constants + error codes, mirror of `imp_abi.h` |
| `Runtime/ImpulseCoreNative.cs` | The P/Invoke surface — every native entry point, one file |
| `Runtime/ImpulseSession.cs` | Session envelope writer/reader (`imp_session.h` layout, byte-explicit) |
| `Runtime/ImpulseCoreInstance.cs` | The class game code holds: one instance = one match (create / push commands / advance / hashes / serialize) |
| `Runtime/ImpulseCorePlugin.cs` | Bootstrap: `Configure(gameId)` once, then ABI + game-id checks before first use |

Game-agnostic by design: command and config layouts are game types and
live in the game repo. The SDK fixes the native library name
(`impulse_core`); the game supplies its game id at startup.

## The native side

The core library is built from the game repo (one source set, three
artifacts): a native test binary, the zkVM guest ELF (OpenVM), and the
library this package loads. Build it against `sdk/` and import it as
`Assets/Plugins/Impulse/<Platform>/<cpu>/impulse_core.*` with the matching
CPU settings (`Linux/x86_64/impulse_core.so` for a dedicated server,
`macOS/arm64/impulse_core.bundle` for the editor on Apple Silicon).

## The pattern this package exists for

Every match is a pure function of `(config, command stream)` — the server
drives the core tick by tick via `ImpulseCoreInstance`, and
`SerializeSession()` produces the artifact anyone can replay: native
re-run, OpenVM execution, or a zk proof. A replay that lands on a
different hash rejects the session (see `LoadSession`).

Clients that predict do it with the same core: `SaveState()` on the server
is the authoritative snapshot a client `RestoreState()`s into, before it
replays its own pending inputs from that tick. A restored instance never
records a session (`SerializeSession()` throws) — the server does.
