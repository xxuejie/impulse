using System.Runtime.InteropServices;

namespace Impulse
{
    /// <summary>
    /// The raw P/Invoke surface of the impulse core ABI — a 1:1 mirror of
    /// <c>imp_abi.h</c>. Game code should not call these directly; use
    /// <see cref="ImpulseCoreInstance"/>, which owns the handle and error
    /// checking. This class exists so the entire native boundary is visible
    /// in one place.
    ///
    /// The library name is fixed by the SDK: a game builds its core as
    /// impulse_core.so / impulse_core.bundle / impulse_core.dll and imports
    /// it with the right platform settings; the game id (not the file name)
    /// tells hosts which game a core implements.
    /// </summary>
    internal static class ImpulseCoreNative
    {
        /// <summary>Base name of the native library (impulse_core.so / impulse_core.bundle / impulse_core.dll), fixed by the SDK.</summary>
        internal const string DllName = "impulse_core";

        // --- lifecycle ---------------------------------------------------------

        [DllImport(DllName, EntryPoint = "imp_abi_version")]
        internal static extern uint AbiVersion();

        [DllImport(DllName, EntryPoint = "imp_game_id")]
        internal static extern uint GameId();

        [DllImport(DllName, EntryPoint = "imp_core_version_string")]
        internal static extern System.IntPtr CoreVersionString();

        // The opaque instance pointer. Never dereferenced in managed code;
        // only passed back to the native side.
        [DllImport(DllName, EntryPoint = "imp_create")]
        internal static extern System.IntPtr Create(byte[] gameConfig, uint gameConfigSize);

        [DllImport(DllName, EntryPoint = "imp_destroy")]
        internal static extern void Destroy(System.IntPtr instance);

        // --- simulation --------------------------------------------------------

        [DllImport(DllName, EntryPoint = "imp_push_cmd")]
        internal static extern int PushCmd(System.IntPtr instance, uint tick, uint player,
            byte[] cmd, uint cmdSize);

        [DllImport(DllName, EntryPoint = "imp_advance")]
        internal static extern int Advance(System.IntPtr instance, uint toTick);

        [DllImport(DllName, EntryPoint = "imp_tick")]
        internal static extern uint Tick(System.IntPtr instance);

        // --- state & outcome ---------------------------------------------------

        [DllImport(DllName, EntryPoint = "imp_outcome")]
        internal static extern int Outcome(System.IntPtr instance);

        [DllImport(DllName, EntryPoint = "imp_state_hash")]
        internal static extern int StateHash(System.IntPtr instance, byte[] outHash);

        [DllImport(DllName, EntryPoint = "imp_initial_hash")]
        internal static extern int InitialHash(System.IntPtr instance, byte[] outHash);

        [DllImport(DllName, EntryPoint = "imp_state_blob")]
        internal static extern int StateBlob(System.IntPtr instance, byte[] outBlob, uint capacity,
            out uint outSize);

        // --- session -----------------------------------------------------------

        [DllImport(DllName, EntryPoint = "imp_serialize_session")]
        internal static extern int SerializeSession(System.IntPtr instance, byte[] outBytes,
            uint capacity, out uint outSize);

        [DllImport(DllName, EntryPoint = "imp_load_session")]
        internal static extern System.IntPtr LoadSession(byte[] bytes, uint size);

        // --- state snapshot (client-side prediction) ----------------------------

        [DllImport(DllName, EntryPoint = "imp_save_state")]
        internal static extern int SaveState(System.IntPtr instance, byte[] outBytes, uint capacity,
            out uint outSize);

        [DllImport(DllName, EntryPoint = "imp_restore_state")]
        internal static extern int RestoreState(System.IntPtr instance, byte[] bytes, uint size);
    }
}
