using System.Text;
using WebhookIngestor.Security;
using Xunit;

namespace WebhookIngestor.Tests;

public sealed class HmacVerifierTests
{
    [Fact]
    public void VerifiesPrimaryAndSecondarySecretsAndRejectsExpired()
    {
        var now = DateTimeOffset.FromUnixTimeSeconds(1734000100);
        var verifier = new HmacVerifier("primary-secret", "secondary-secret", 300);
        var body = Encoding.UTF8.GetBytes("""{"event_id":"evt-1"}""");
        var ts = "1734000000";

        var (okPrimary, _) = verifier.Verify(ts, HmacVerifier.ComputeSignature("primary-secret", ts, body), body, now);
        Assert.True(okPrimary);

        var (okSecondary, _) = verifier.Verify(ts, HmacVerifier.ComputeSignature("secondary-secret", ts, body), body, now);
        Assert.True(okSecondary);

        var (okExpired, reason) = verifier.Verify("1733999000", HmacVerifier.ComputeSignature("primary-secret", "1733999000", body), body, now);
        Assert.False(okExpired);
        Assert.Equal("expired_timestamp", reason);
    }
}
