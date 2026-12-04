import assert from "node:assert/strict";
import { test } from "node:test";
import { createTotpSession, getTotpWindow } from "../src/features/twofa/totp.ts";

// RFC 6238 附录 B 的公开测试向量，不使用实际用户密钥。
const publicSecret = "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ";

test("RFC 6238 SHA-1 六位验证码与前导零", () => {
  const session = createTotpSession(publicSecret);
  const fixtures = [[59, "287082"], [1111111109, "081804"], [1111111111, "050471"], [1234567890, "005924"], [2000000000, "279037"], [20000000000, "353130"]] as const;
  for (const [seconds, expected] of fixtures) {
    assert.equal(session.codeAt(getTotpWindow(seconds * 1000).counter), expected);
  }
  session.clear();
  assert.throws(() => session.codeAt(0), /已清除/);
  assert.throws(() => session.importUri(), /已清除/);
});

test("Base32 大小写、空白与标准填充", () => {
  const original = createTotpSession("MZXW6");
  const equivalent = createTotpSession(" mz xw6===\n");
  assert.equal(equivalent.codeAt(1), original.codeAt(1));
});

test("拒绝错误 Base32、Unicode 大小写折叠、非法尾位和超长输入", () => {
  for (const input of ["", "   ", "A", "ABC", "ABCDEF", "ABCD01", "M=Y", "MY=", "MY=======", "MZ======", "中文", "ßA", "A".repeat(1025)]) {
    assert.throws(() => createTotpSession(input));
  }
});

test("30 秒边界和大于 32 位的时间", () => {
  assert.deepEqual(getTotpWindow(0), { counter: 0, remaining: 30 });
  assert.deepEqual(getTotpWindow(29_999), { counter: 0, remaining: 1 });
  assert.deepEqual(getTotpWindow(30_000), { counter: 1, remaining: 30 });
  assert.deepEqual(getTotpWindow(59_999), { counter: 1, remaining: 1 });
  assert.equal(getTotpWindow(20_000_000_000_000).counter, 666_666_666);
  for (const value of [-1, NaN, Infinity, 0.5, Number.MAX_SAFE_INTEGER + 1]) assert.throws(() => getTotpWindow(value));
});

test("二维码地址携带标准参数，可被身份验证器导入", () => {
  const uri = new URL(createTotpSession(publicSecret).importUri());
  assert.equal(uri.protocol, "otpauth:");
  assert.equal(uri.hostname, "totp");
  assert.equal(decodeURIComponent(uri.pathname), "/随心百宝:2FA");
  assert.equal(uri.searchParams.get("issuer"), "随心百宝");
  assert.equal(uri.searchParams.get("secret"), publicSecret);
  assert.equal(uri.searchParams.get("algorithm"), "SHA1");
  assert.equal(uri.searchParams.get("digits"), "6");
  assert.equal(uri.searchParams.get("period"), "30");
});
