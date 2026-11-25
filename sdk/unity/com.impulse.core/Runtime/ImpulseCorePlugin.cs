using System;
using System.Runtime.InteropServices;
using System.Text;
using UnityEngine;

namespace Impulse
{
    /// <summary>
    /// One-time native-library bootstrap. Unity resolves DllImports by plugin
    /// file name once the plugin is imported for the right platform, so
    /// "loading" here means: verify the loaded core is the one this game
    /// expects before any handle is created, and say something useful when it
    /// isn't (a mismatched core silently producing wrong hashes is the worst
    /// failure mode this package can have).
    ///
    /// Expected plugin layout in the game project:
    /// <code>
    ///   Assets/Plugins/Impulse/
    ///     Linux/x86_64/impulse_core.so      dedicated server (Linux) + editor on Linux
    ///     macOS/arm64/impulse_core.bundle   editor on Apple Silicon
    ///     (Windows/x86_64/impulse_core.dll  later)
    /// </code>
    /// The library is the game's core built against sdk/ (same sources as
    /// its zkVM guest ELF and native test binary). The game supplies its
    /// game id once at startup via <see cref="Configure"/>; the check below
    /// then refuses a stale or foreign core before any instance exists.
    /// </summary>
    public static class ImpulseCorePlugin
    {
        private static bool _loaded;
        private static bool _configured;
        private static ushort _expectedGameId;

        /// <summary>
        /// Declares which game this project ships: the game id its core
        /// reports (games allocate ids in their own headers; 0 is invalid).
        /// Call once at startup, before creating any instance.
        /// </summary>
        public static void Configure(ushort expectedGameId)
        {
            if (expectedGameId == 0)
                throw new ArgumentOutOfRangeException(nameof(expectedGameId), "game id 0 is reserved (invalid)");
            _expectedGameId = expectedGameId;
            _configured = true;
        }

        /// <summary>
        /// Verifies the native core is present and compatible. Safe to call
        /// repeatedly; the first call does the work. Throws with an
        /// actionable message on mismatch.
        /// </summary>
        public static void EnsureLoaded()
        {
            if (_loaded) return;
            if (!_configured)
                throw new InvalidOperationException(
                    "impulse: call ImpulseCorePlugin.Configure(gameId) at startup first " +
                    "(the game id of the core this project ships).");

            uint abi;
            uint game;
            try
            {
                abi = ImpulseCoreNative.AbiVersion();
                game = ImpulseCoreNative.GameId();
            }
            catch (DllNotFoundException)
            {
                throw new InvalidOperationException(
                    "impulse: native core library not found. Import impulse_core (the game's " +
                    "core built against sdk/) under Assets/Plugins/Impulse/<Platform>/ with the " +
                    "correct CPU settings, and make sure the build target matches.");
            }

            if (abi != ImpulseAbi.AbiVersion)
                throw new InvalidOperationException(
                    $"impulse: ABI mismatch: package binds v{ImpulseAbi.AbiVersion}, core reports v{abi}. " +
                    "Update the package or rebuild the core from the same sdk/ headers.");

            if (game != _expectedGameId)
                throw new InvalidOperationException(
                    $"impulse: wrong core loaded: expected game id {_expectedGameId}, core reports {game}. " +
                    "Another game's impulse_core (or a stale build) is in the project.");

            Debug.Log($"impulse: core ready ({ReadVersionString()}, abi v{abi}, game id {game})");
            _loaded = true;
        }

        /// <summary>The core's version string (called after a successful EnsureLoaded).</summary>
        public static string ReadVersionString()
        {
            IntPtr ptr = ImpulseCoreNative.CoreVersionString();
            return ptr == IntPtr.Zero ? "<null>" : Marshal.PtrToStringAnsi(ptr);
        }

        /// <summary>Renders a 32-byte hash as lowercase hex (logging / UI).</summary>
        public static string ToHex(byte[] hash)
        {
            if (hash == null || hash.Length == 0) return string.Empty;
            var sb = new StringBuilder(hash.Length * 2);
            foreach (byte b in hash) sb.Append(b.ToString("x2"));
            return sb.ToString();
        }
    }
}
