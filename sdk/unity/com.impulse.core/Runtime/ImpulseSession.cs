using System;
using System.Collections.Generic;

namespace Impulse
{
    /// <summary>
    /// Managed mirror of the impulse session envelope
    /// (<c>imp_session.h</c>) plus the command-record layout. The session is
    /// THE artifact of the whole scheme: initial state + every player command
    /// + the hashes a re-execution must reproduce, laid out so any impulse
    /// core (native, zkVM) replays it identically.
    ///
    /// Serialization here is deliberately explicit byte-by-byte code instead
    /// of struct marshalling: the wire format must be readable next to the
    /// C header, with no hidden padding or platform surprises.
    ///
    /// Layout (little-endian):
    /// <code>
    ///   +0   ImpSessionEnvelope   96 bytes, magic "IMPSESV2"
    ///   +96  game config blob     game_header_size bytes (game-defined)
    ///   ..   ImpSessionCmd[]      16 bytes each
    /// </code>
    /// </summary>
    public static class ImpulseSession
    {
        /// <summary>Session format magic bytes ("IMPSESV2").</summary>
        public static readonly byte[] Magic = { (byte)'I', (byte)'M', (byte)'P', (byte)'S', (byte)'E', (byte)'S', (byte)'V', (byte)'2' };

        /// <summary>Session format version this package reads and writes.</summary>
        public const ushort Version = 2;

        /// <summary>Size of the fixed envelope in bytes.</summary>
        public const int EnvelopeSize = 96;

        /// <summary>Size of one command record in bytes.</summary>
        public const int CmdSize = 16;

        /// <summary>Per-player command payload width the envelope records.</summary>
        public const int CmdPayloadSize = 8;

        /// <summary>
        /// One recorded command: which tick it applied at (1-based), which
        /// player made it, and the 8 game-defined payload bytes.
        /// </summary>
        public struct Command
        {
            /// <summary>The tick the command applied at. Ticks start at 1.</summary>
            public uint Tick;

            /// <summary>The player the command belongs to (0-based).</summary>
            public byte Player;

            /// <summary>The 8 command payload bytes, game-defined layout.</summary>
            public byte[] Payload;
        }

        /// <summary>In-memory view of the envelope fields (read via <see cref="ReadEnvelope"/>).</summary>
        public struct Envelope
        {
            public ushort Version;
            public ushort GameId;
            public uint TickRate;
            public uint TotalTicks;
            public uint NumCommands;
            public uint GameHeaderSize;
            public byte[] InitialHash;
            public byte[] FinalHash;
        }

        /// <summary>
        /// Builds complete session bytes: envelope + config blob + commands.
        /// This is the managed-side counterpart of imp_serialize_session —
        /// a recorder can use either (they are byte-compatible); this one
        /// exists for tests and for assembling sessions without a live core.
        /// </summary>
        /// <param name="gameId">The core that must replay this session (IMP_GAME_*).</param>
        /// <param name="tickRate">Ticks per second (e.g. 60).</param>
        /// <param name="totalTicks">Ticks the match ran (the decisive tick).</param>
        /// <param name="gameConfig">The game config blob the match was created from.</param>
        /// <param name="commands">Every accepted command, in application order.</param>
        /// <param name="initialHash">32-byte initial state hash (imp_initial_hash).</param>
        /// <param name="finalHash">32-byte final state hash, or null while the match is running.</param>
        public static byte[] Write(ushort gameId, uint tickRate, uint totalTicks,
            byte[] gameConfig, IReadOnlyList<Command> commands, byte[] initialHash, byte[] finalHash)
        {
            if (gameConfig == null) throw new ArgumentNullException(nameof(gameConfig));
            if (initialHash == null || initialHash.Length != 32) throw new ArgumentException("initial hash must be 32 bytes", nameof(initialHash));

            byte[] bytes = new byte[EnvelopeSize + gameConfig.Length + commands.Count * CmdSize];
            int p = 0;

            // Envelope.
            Array.Copy(Magic, 0, bytes, p, 8); p += 8;
            WriteU16(bytes, ref p, Version);
            WriteU16(bytes, ref p, gameId);
            WriteU32(bytes, ref p, tickRate);
            WriteU32(bytes, ref p, totalTicks);
            WriteU32(bytes, ref p, (uint)commands.Count);
            WriteU32(bytes, ref p, (uint)gameConfig.Length);
            WriteU32(bytes, ref p, 0); // reserved
            Array.Copy(initialHash, 0, bytes, p, 32); p += 32;
            Array.Copy(finalHash ?? new byte[32], 0, bytes, p, 32); p += 32;

            // Config blob.
            Array.Copy(gameConfig, 0, bytes, p, gameConfig.Length); p += gameConfig.Length;

            // Command records.
            for (int i = 0; i < commands.Count; i++)
            {
                Command cmd = commands[i];
                if (cmd.Payload == null || cmd.Payload.Length != CmdPayloadSize)
                    throw new ArgumentException($"command {i} payload must be {CmdPayloadSize} bytes");
                WriteU32(bytes, ref p, cmd.Tick);
                bytes[p++] = cmd.Player;
                bytes[p++] = 0; bytes[p++] = 0; bytes[p++] = 0; // pad
                Array.Copy(cmd.Payload, 0, bytes, p, CmdPayloadSize); p += CmdPayloadSize;
            }

            return bytes;
        }

        /// <summary>Parses the envelope of a session blob. Returns false if the magic or version does not match.</summary>
        public static bool ReadEnvelope(byte[] session, out Envelope envelope)
        {
            envelope = default(Envelope);
            if (session == null || session.Length < EnvelopeSize) return false;
            for (int i = 0; i < 8; i++)
                if (session[i] != Magic[i]) return false;

            int p = 8;
            envelope.Version = ReadU16(session, ref p);
            if (envelope.Version != Version) return false;
            envelope.GameId = ReadU16(session, ref p);
            envelope.TickRate = ReadU32(session, ref p);
            envelope.TotalTicks = ReadU32(session, ref p);
            envelope.NumCommands = ReadU32(session, ref p);
            envelope.GameHeaderSize = ReadU32(session, ref p);
            p += 4; // reserved
            envelope.InitialHash = ReadBytes(session, ref p, 32);
            envelope.FinalHash = ReadBytes(session, ref p, 32);
            return true;
        }

        /// <summary>Total size a session with this envelope occupies (sanity check for byte counts).</summary>
        public static long TotalSize(Envelope envelope)
        {
            return EnvelopeSize + envelope.GameHeaderSize + (long)envelope.NumCommands * CmdSize;
        }

        // --- little-endian primitives -------------------------------------------

        private static void WriteU16(byte[] b, ref int p, ushort v)
        {
            b[p++] = (byte)v;
            b[p++] = (byte)(v >> 8);
        }

        private static void WriteU32(byte[] b, ref int p, uint v)
        {
            b[p++] = (byte)v;
            b[p++] = (byte)(v >> 8);
            b[p++] = (byte)(v >> 16);
            b[p++] = (byte)(v >> 24);
        }

        private static ushort ReadU16(byte[] b, ref int p)
        {
            ushort v = (ushort)(b[p] | (b[p + 1] << 8));
            p += 2;
            return v;
        }

        private static uint ReadU32(byte[] b, ref int p)
        {
            uint v = (uint)(b[p] | (b[p + 1] << 8) | (b[p + 2] << 16) | (b[p + 3] << 24));
            p += 4;
            return v;
        }

        private static byte[] ReadBytes(byte[] b, ref int p, int count)
        {
            byte[] result = new byte[count];
            Array.Copy(b, p, result, 0, count);
            p += count;
            return result;
        }
    }
}
