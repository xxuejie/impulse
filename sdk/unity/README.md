# impulse sdk/unity — Unity plugin package

`com.impulse.core/` is the UPM package binding a game's deterministic core
(imp_abi.h) into Unity. Game-agnostic: the SDK fixes the native library
name (`impulse_core`) and reserves game id 0; a game allocates its own id
and declares it at startup with `ImpulseCorePlugin.Configure(gameId)`.

Sibling directories for other engines may follow later (`sdk/unreal/`,
`sdk/godot/`), binding the same ABI.

The package is consumed by a game repo as a local package, e.g. in the
game project's `Packages/manifest.json`:

```json
"com.impulse.core": "file:../../impulse/sdk/unity/com.impulse.core"
```
