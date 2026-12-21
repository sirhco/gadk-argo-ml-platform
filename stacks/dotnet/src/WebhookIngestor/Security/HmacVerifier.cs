using System.Security.Cryptography;
using System.Text;

namespace WebhookIngestor.Security;

public sealed class HmacVerifier
{
    private const string Prefix = "v1=";
    private readonly byte[] _primary;
    private readonly byte[]? _secondary;
    private readonly long _replayWindowSeconds;

    public HmacVerifier(string primarySecret, string? secondarySecret = null, long replayWindowSeconds = 300)
    {
        if (string.IsNullOrWhiteSpace(primarySecret))
            throw new ArgumentException("Primary HMAC secret must be non-empty.", nameof(primarySecret));

        _primary = Encoding.UTF8.GetBytes(primarySecret);
        _secondary = string.IsNullOrWhiteSpace(secondarySecret) ? null : Encoding.UTF8.GetBytes(secondarySecret);
        _replayWindowSeconds = replayWindowSeconds;
    }

    public static string ComputeSignature(string secret, string timestamp, ReadOnlySpan<byte> body)
    {
        using var hmac = new HMACSHA256(Encoding.UTF8.GetBytes(secret));
        var payload = Combine(timestamp, body);
        var hash = hmac.ComputeHash(payload);
        return Prefix + Convert.ToHexString(hash).ToLowerInvariant();
    }

    public (bool Valid, string Reason) Verify(string timestampHeader, string signatureHeader, ReadOnlySpan<byte> body, DateTimeOffset nowUtc)
    {
        if (string.IsNullOrWhiteSpace(timestampHeader) || string.IsNullOrWhiteSpace(signatureHeader))
            return (false, "missing_header");

        if (!long.TryParse(timestampHeader.Trim(), out var ts))
            return (false, "invalid_format");

        var sig = signatureHeader.Trim();
        if (!sig.StartsWith(Prefix, StringComparison.Ordinal))
            return (false, "invalid_format");

        byte[] provided;
        try
        {
            provided = Convert.FromHexString(sig[Prefix.Length..]);
        }
        catch (FormatException)
        {
            return (false, "invalid_format");
        }
        if (provided.Length != 32)
            return (false, "invalid_format");

        var nowUnix = nowUtc.ToUnixTimeSeconds();
        if (nowUnix - ts > _replayWindowSeconds)
            return (false, "expired_timestamp");
        if (ts - nowUnix > _replayWindowSeconds)
            return (false, "future_timestamp");

        if (VerifyWithKey(_primary, timestampHeader.Trim(), body, provided))
            return (true, string.Empty);

        if (_secondary is not null && VerifyWithKey(_secondary, timestampHeader.Trim(), body, provided))
            return (true, string.Empty);

        return (false, "mismatch");
    }

    private static bool VerifyWithKey(byte[] key, string timestamp, ReadOnlySpan<byte> body, byte[] provided)
    {
        using var hmac = new HMACSHA256(key);
        var expected = hmac.ComputeHash(Combine(timestamp, body));
        return CryptographicOperations.FixedTimeEquals(expected, provided);
    }

    private static byte[] Combine(string timestamp, ReadOnlySpan<byte> body)
    {
        var prefix = Encoding.UTF8.GetBytes(timestamp + ".");
        var combined = new byte[prefix.Length + body.Length];
        Buffer.BlockCopy(prefix, 0, combined, 0, prefix.Length);
        body.CopyTo(combined.AsSpan(prefix.Length));
        return combined;
    }
}
