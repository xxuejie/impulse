namespace Impulse
{
    /// <summary>
    /// Constants of the impulse core C ABI (<c>imp_abi.h</c>) and its error
    /// codes. This file is the managed mirror of the header: if the header
    /// changes, this changes with it (the ABI version guards drift at
    /// runtime — see <see cref="ImpulseCorePlugin"/>).
    /// </summary>
    public static class ImpulseAbi
    {
        /// <summary>ABI surface version this package binds against. The native core must report the same value.</summary>
        public const uint AbiVersion = 1;

        /// <summary>All calls return this (0) on success.</summary>
        public const int Ok = 0;

        /// <summary>A null handle or malformed argument was passed.</summary>
        public const int ErrArg = -1;

        /// <summary>Call-order violation (e.g. re-pushing an already consumed tick).</summary>
        public const int ErrState = -2;

        /// <summary>A caller-provided output buffer was too small (the required size is still reported).</summary>
        public const int ErrOverflow = -3;

        /// <summary>Malformed config or session bytes.</summary>
        public const int ErrFormat = -4;

        /// <summary>Unsupported version or game id.</summary>
        public const int ErrUnsupported = -5;

        /// <summary>Returns a human-readable name for an ABI return code.</summary>
        /// <param name="code">A value returned by any imp_* call.</param>
        public static string NameOf(int code)
        {
            switch (code)
            {
                case Ok: return "OK";
                case ErrArg: return "ERR_ARG (null handle / bad argument)";
                case ErrState: return "ERR_STATE (call order violation)";
                case ErrOverflow: return "ERR_OVERFLOW (buffer too small)";
                case ErrFormat: return "ERR_FORMAT (malformed config/session bytes)";
                case ErrUnsupported: return "ERR_UNSUPPORTED (version / game id)";
                default: return $"UNKNOWN ({code})";
            }
        }
    }

    /// <summary>Thrown when a native ABI call reports anything other than <see cref="ImpulseAbi.Ok"/>.</summary>
    public class ImpulseCoreException : System.Exception
    {
        /// <summary>The raw ABI return code.</summary>
        public readonly int Code;

        public ImpulseCoreException(string operation, int code)
            : base($"impulse: {operation} failed: {ImpulseAbi.NameOf(code)}")
        {
            Code = code;
        }
    }
}
