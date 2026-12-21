import { createHash, createHmac, timingSafeEqual } from "node:crypto";

const SIGNATURE_PREFIX = "v1=";
const IDEM_KEY_REGEX = /^[A-Za-z0-9._:-]{1,128}$/;

export function computeSignature(secret: string, timestamp: string, body: Buffer): string {
  const mac = createHmac("sha256", secret);
  mac.update(timestamp);
  mac.update(".");
  mac.update(body);
  return `${SIGNATURE_PREFIX}${mac.digest("hex")}`;
}

export function payloadHash(body: Buffer): string {
  return createHash("sha256").update(body).digest("hex");
}

export function validateIdempotencyKey(key: string): boolean {
  return IDEM_KEY_REGEX.test(key);
}

export class Verifier {
  private readonly primary: Buffer;
  private readonly secondary: Buffer | null;
  private readonly replayWindowSeconds: number;

  constructor(primarySecret: string, secondarySecret = "", replayWindowSeconds = 300) {
    if (!primarySecret) {
      throw new Error("primarySecret must be non-empty");
    }
    this.primary = Buffer.from(primarySecret, "utf8");
    this.secondary = secondarySecret ? Buffer.from(secondarySecret, "utf8") : null;
    this.replayWindowSeconds = replayWindowSeconds;
  }

  verify(
    timestampHeader: string,
    signatureHeader: string,
    body: Buffer,
    nowUnix = Math.floor(Date.now() / 1000)
  ): { valid: boolean; reason: string } {
    const tsStr = timestampHeader.trim();
    const sigStr = signatureHeader.trim();
    if (!tsStr || !sigStr) {
      return { valid: false, reason: "missing_header" };
    }
    const tsInt = Number.parseInt(tsStr, 10);
    if (!Number.isFinite(tsInt) || String(tsInt) !== tsStr) {
      return { valid: false, reason: "invalid_format" };
    }
    if (!sigStr.startsWith(SIGNATURE_PREFIX)) {
      return { valid: false, reason: "invalid_format" };
    }
    const hexPart = sigStr.slice(SIGNATURE_PREFIX.length);
    if (!/^[0-9a-f]{64}$/i.test(hexPart)) {
      return { valid: false, reason: "invalid_format" };
    }
    const provided = Buffer.from(hexPart, "hex");
    if (nowUnix - tsInt > this.replayWindowSeconds) {
      return { valid: false, reason: "expired_timestamp" };
    }
    if (tsInt - nowUnix > this.replayWindowSeconds) {
      return { valid: false, reason: "future_timestamp" };
    }
    if (this.verifyWithKey(this.primary, tsStr, body, provided)) {
      return { valid: true, reason: "" };
    }
    if (this.secondary && this.verifyWithKey(this.secondary, tsStr, body, provided)) {
      return { valid: true, reason: "" };
    }
    return { valid: false, reason: "mismatch" };
  }

  private verifyWithKey(key: Buffer, timestamp: string, body: Buffer, provided: Buffer): boolean {
    const expected = createHmac("sha256", key).update(`${timestamp}.`).update(body).digest();
    return expected.length === provided.length && timingSafeEqual(expected, provided);
  }
}
