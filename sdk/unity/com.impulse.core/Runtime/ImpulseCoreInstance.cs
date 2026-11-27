using System;

namespace Impulse
{
    /// <summary>
    /// Owns one native core instance: one simulated match. This is the class
    /// game code holds — the P/Invoke surface, handle lifetime and error
    /// codes are all contained here.
    ///
    /// Typical server-side lifecycle (the "recorder" pattern that makes
    /// every match provable):
    /// <code>
    ///   var core = ImpulseCoreInstance.Create(gameConfigBytes);
    ///   byte[] initialHash = core.GetInitialHash();
    ///   foreach (tick) {
    ///       core.PushCommand(tick, player, cmdBytes);   // 8 bytes, quantized
    ///       core.Advance(tick);                          // run to this tick
    ///       // read state / render from core.GetStateBlob()
    ///   }
    ///   byte[] session = core.SerializeSession();        // + final hash inside
    ///   core.Dispose();
    /// </code>
    /// The session bytes replay bit-identically on any impulse core —
    /// native re-run, OpenVM zkVM execution, or a zk proof (M2 validated).
    /// </summary>
    public sealed class ImpulseCoreInstance : IDisposable
    {
        private IntPtr _instance;
        private readonly string _versionString;

        private ImpulseCoreInstance(IntPtr instance)
        {
            _instance = instance;
            _versionString = ImpulseCorePlugin.ReadVersionString();
        }

        /// <summary>The core's version string (e.g. "mygame-core 1.2.0").</summary>
        public string CoreVersion => _versionString;

        /// <summary>True while the instance is alive (not disposed).</summary>
        public bool IsAlive => _instance != IntPtr.Zero;

        // --- lifecycle -----------------------------------------------------------

        /// <summary>
        /// Creates a match from a game config blob (little-endian,
        /// game-defined layout). The instance starts at
        /// tick 0 in its initial state; <see cref="GetInitialHash"/> is
        /// immediately available.
        /// </summary>
        /// <exception cref="ImpulseCoreException">If the core rejects the config bytes.</exception>
        public static ImpulseCoreInstance Create(byte[] gameConfig)
        {
            if (gameConfig == null) throw new ArgumentNullException(nameof(gameConfig));
            ImpulseCorePlugin.EnsureLoaded();
            IntPtr instance = ImpulseCoreNative.Create(gameConfig, (uint)gameConfig.Length);
            if (instance == IntPtr.Zero)
                throw new ImpulseCoreException("imp_create", ImpulseAbi.ErrFormat);
            return new ImpulseCoreInstance(instance);
        }

        /// <summary>
        /// Replays a recorded session (the bytes <see cref="SerializeSession"/>
        /// or <see cref="ImpulseSession.Write"/> produce). Verifies the
        /// recorded initial hash and — when the match is over — the claimed
        /// final hash; a mismatch is a rejection (null return, no exception:
        /// rejection is an expected outcome for untrusted input, not a
        /// failure of the binding).
        /// </summary>
        public static ImpulseCoreInstance LoadSession(byte[] session)
        {
            if (session == null) throw new ArgumentNullException(nameof(session));
            ImpulseCorePlugin.EnsureLoaded();
            IntPtr instance = ImpulseCoreNative.LoadSession(session, (uint)session.Length);
            return instance == IntPtr.Zero ? null : new ImpulseCoreInstance(instance);
        }

        public void Dispose()
        {
            if (_instance != IntPtr.Zero)
            {
                ImpulseCoreNative.Destroy(_instance);
                _instance = IntPtr.Zero;
            }
        }

        private void ThrowIfDead()
        {
            if (_instance == IntPtr.Zero)
                throw new ObjectDisposedException(nameof(ImpulseCoreInstance));
        }

        // --- simulation ------------------------------------------------------------

        /// <summary>
        /// Queues one player command for one tick. <paramref name="command"/>
        /// must be exactly 8 bytes, integer-quantized by the game adapter
        /// before it reaches this boundary (the determinism contract lives
        /// in the game, not here). Ticks with no command repeat the player's
        /// last command.
        /// </summary>
        /// <exception cref="ImpulseCoreException">ERR_ARG on a bad argument, ERR_STATE on tick-order violations.</exception>
        public void PushCommand(uint tick, uint player, byte[] command)
        {
            ThrowIfDead();
            if (command == null || command.Length != ImpulseSession.CmdPayloadSize)
                throw new ArgumentException($"command must be {ImpulseSession.CmdPayloadSize} bytes", nameof(command));
            int rc = ImpulseCoreNative.PushCmd(_instance, tick, player, command, (uint)command.Length);
            if (rc != ImpulseAbi.Ok) throw new ImpulseCoreException($"imp_push_cmd(t={tick}, p={player})", rc);
        }

        /// <summary>Advances the simulation to <paramref name="toTick"/> (inclusive). No-op past match end.</summary>
        public void Advance(uint toTick)
        {
            ThrowIfDead();
            int rc = ImpulseCoreNative.Advance(_instance, toTick);
            if (rc != ImpulseAbi.Ok) throw new ImpulseCoreException($"imp_advance({toTick})", rc);
        }

        /// <summary>The tick the instance has advanced to. Frozen at the match's decisive tick once over.</summary>
        public uint Tick
        {
            get { ThrowIfDead(); return ImpulseCoreNative.Tick(_instance); }
        }

        // --- state & outcome ---------------------------------------------------------

        /// <summary>
        /// The game-defined outcome code. 0 means "still running"; anything
        /// else is game-defined (e.g. 1 = player A wins, 2 = player B wins).
        /// </summary>
        public int Outcome
        {
            get { ThrowIfDead(); return ImpulseCoreNative.Outcome(_instance); }
        }

        /// <summary>Keccak-256 over the full deterministic state at the current tick — the value a replay must reproduce bit-for-bit,
        /// and the one an EVM contract recomputes with the keccak256 opcode.</summary>
        public byte[] GetStateHash()
        {
            ThrowIfDead();
            byte[] hash = new byte[32];
            int rc = ImpulseCoreNative.StateHash(_instance, hash);
            if (rc != ImpulseAbi.Ok) throw new ImpulseCoreException("imp_state_hash", rc);
            return hash;
        }

        /// <summary>Keccak-256 of the initial state (tick 0). Constant for the instance's lifetime.</summary>
        public byte[] GetInitialHash()
        {
            ThrowIfDead();
            byte[] hash = new byte[32];
            int rc = ImpulseCoreNative.InitialHash(_instance, hash);
            if (rc != ImpulseAbi.Ok) throw new ImpulseCoreException("imp_initial_hash", rc);
            return hash;
        }

        /// <summary>
        /// The render-relevant state at the current tick (game-defined
        /// layout — typically positions, velocities and game flags). Used
        /// for interpolation on
        /// the client / relay on the server.
        /// </summary>
        public byte[] GetStateBlob()
        {
            ThrowIfDead();
            uint size;
            int rc = ImpulseCoreNative.StateBlob(_instance, null, 0, out size);
            if (rc != ImpulseAbi.ErrOverflow || size == 0)
                throw new ImpulseCoreException("imp_state_blob (size query)", rc == ImpulseAbi.Ok ? ImpulseAbi.ErrState : rc);
            byte[] blob = new byte[size];
            uint written;
            rc = ImpulseCoreNative.StateBlob(_instance, blob, size, out written);
            if (rc != ImpulseAbi.Ok) throw new ImpulseCoreException("imp_state_blob", rc);
            return blob;
        }

        // --- session -------------------------------------------------------------------

        /// <summary>
        /// Serializes the session so far: envelope + config + every accepted
        /// command, with the final hash stamped in once the match is over.
        /// This is the artifact to persist per match — replayable by anyone.
        /// </summary>
        public byte[] SerializeSession()
        {
            ThrowIfDead();
            uint size;
            int rc = ImpulseCoreNative.SerializeSession(_instance, null, 0, out size);
            if (rc != ImpulseAbi.ErrOverflow || size == 0)
                throw new ImpulseCoreException("imp_serialize_session (size query)", rc == ImpulseAbi.Ok ? ImpulseAbi.ErrState : rc);
            byte[] bytes = new byte[size];
            uint written;
            rc = ImpulseCoreNative.SerializeSession(_instance, bytes, size, out written);
            if (rc != ImpulseAbi.Ok) throw new ImpulseCoreException("imp_serialize_session", rc);
            return bytes;
        }

        // --- state snapshot (client-side prediction) --------------------------------

        /// <summary>
        /// The state needed to continue this match bit-identically from the
        /// current tick — what a client restores to before replaying its
        /// pending inputs (see <see cref="RestoreState"/>). Game-defined
        /// layout, canonical bytes for a given tick and state.
        /// </summary>
        public byte[] SaveState()
        {
            ThrowIfDead();
            uint size;
            int rc = ImpulseCoreNative.SaveState(_instance, null, 0, out size);
            if (rc != ImpulseAbi.ErrOverflow || size == 0)
                throw new ImpulseCoreException("imp_save_state (size query)", rc == ImpulseAbi.Ok ? ImpulseAbi.ErrState : rc);
            byte[] bytes = new byte[size];
            uint written;
            rc = ImpulseCoreNative.SaveState(_instance, bytes, size, out written);
            if (rc != ImpulseAbi.Ok) throw new ImpulseCoreException("imp_save_state", rc);
            return bytes;
        }

        /// <summary>
        /// Re-seeds this instance from <see cref="SaveState"/> bytes (a
        /// server's authoritative snapshot): the instance continues from the
        /// snapshot's tick and the next command must be for a later tick. The
        /// recorded session is discarded — <see cref="SerializeSession"/>
        /// fails afterwards; a predicting client does not record.
        /// </summary>
        /// <exception cref="ImpulseCoreException">ERR_FORMAT on bytes that are not a snapshot of the same config.</exception>
        public void RestoreState(byte[] snapshot)
        {
            ThrowIfDead();
            if (snapshot == null) throw new ArgumentNullException(nameof(snapshot));
            int rc = ImpulseCoreNative.RestoreState(_instance, snapshot, (uint)snapshot.Length);
            if (rc != ImpulseAbi.Ok) throw new ImpulseCoreException("imp_restore_state", rc);
        }
    }
}
