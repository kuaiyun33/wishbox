import { hmac } from "@noble/hashes/hmac.js";
import { sha1 } from "@noble/hashes/legacy.js";

/** TOTP 默认有效期（秒）。 */
export const totpPeriod = 30;
export const maxTotpInputLength = 1024;

const alphabet = "ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
const issuer = "随心百宝";

export interface TotpWindow {
  counter: number;
  remaining: number;
}

export interface TotpSession {
  codeAt(counter: number): string;
  importUri(): string;
  clear(): void;
}

/** 解析标准 Base32，拒绝缩短、额外填充、非零尾位和非 ASCII 字母。 */
function decodeSecret(input: string): { secret: string; bytes: Uint8Array } {
  if (input.length > maxTotpInputLength) throw new Error("密钥过长，请检查复制内容");
  const value = input.replace(/\s/g, "");
  if (!value) throw new Error("请输入双重验证密钥");
  if (!/^[A-Za-z2-7]+={0,6}$/.test(value)) {
    throw new Error("密钥应为 Base32 字符 A–Z、2–7，可带空格与末尾填充");
  }
  const secret = value.replace(/=+$/, "").toUpperCase();
  const remainder = secret.length % 8;
  const padding = value.length - secret.length;
  if (![0, 2, 4, 5, 7].includes(remainder) || (padding > 0 && padding !== (8 - remainder) % 8)) {
    throw new Error("密钥长度或 Base32 填充不完整");
  }
  const bytes = new Uint8Array(Math.floor(secret.length * 5 / 8));
  let buffer = 0;
  let bits = 0;
  let index = 0;
  for (const character of secret) {
    buffer = (buffer << 5) | alphabet.indexOf(character);
    bits += 5;
    if (bits < 8) continue;
    bits -= 8;
    bytes[index++] = (buffer >>> bits) & 255;
    buffer &= (1 << bits) - 1;
  }
  if (buffer !== 0) {
    bytes.fill(0);
    throw new Error("密钥末尾的 Base32 编码无效");
  }
  return { secret, bytes };
}

/** 使用 Unix 毫秒时间计算当前验证码窗口及剩余秒数。 */
export function getTotpWindow(timestamp = Date.now()): TotpWindow {
  if (!Number.isSafeInteger(timestamp) || timestamp < 0) {
    throw new Error("系统时间无效");
  }
  const seconds = Math.floor(timestamp / 1000);
  return { counter: Math.floor(seconds / totpPeriod), remaining: totpPeriod - seconds % totpPeriod };
}

/** 建立只存在于页面内存的会话；调用 clear 后主动清除原始密钥字节。 */
export function createTotpSession(input: string): TotpSession {
  const decoded = decodeSecret(input);
  let secret = decoded.secret;
  const { bytes } = decoded;

  function requireActive(): void {
    if (!secret) throw new Error("验证码会话已清除");
  }

  return {
    codeAt(counter) {
      requireActive();
      if (!Number.isSafeInteger(counter) || counter < 0) throw new Error("验证码窗口无效");
      const message = new Uint8Array(8);
      new DataView(message.buffer).setBigUint64(0, BigInt(counter));
      // RFC 6238：HMAC-SHA1、动态截断、十进制前导零。
      const digest = hmac(sha1, bytes, message);
      try {
        const data = new DataView(digest.buffer, digest.byteOffset, digest.byteLength);
        const offset = data.getUint8(data.byteLength - 1) & 0x0f;
        const value = data.getUint32(offset) & 0x7fffffff;
        return String(value % 1_000_000).padStart(6, "0");
      } finally {
        digest.fill(0);
      }
    },
    importUri() {
      requireActive();
      const params = new URLSearchParams({ secret, issuer, algorithm: "SHA1", digits: "6", period: String(totpPeriod) });
      return `otpauth://totp/${encodeURIComponent(issuer)}:2FA?${params}`;
    },
    clear() {
      bytes.fill(0);
      secret = "";
    },
  };
}
