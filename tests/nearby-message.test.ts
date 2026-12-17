import assert from "node:assert/strict";
import test from "node:test";
import { linkSource, parseMessageLinks } from "../src/features/nearby/nearby-message.ts";

test("微信单链接保留参数、锚点和原文两端的空白", () => {
  const text = "  https://mp.weixin.qq.com/s?__biz=example==&mid=123#rd\n";
  const { parts, first, standalone } = parseMessageLinks(text);
  assert.ok(first && standalone);
  assert.equal(first.href, text.trim());
  assert.equal(linkSource(first, text), "微信公众号文章");
  assert.equal(parts.map(part => part.text).join(""), text);
});

test("单链接的中文路径和参数完整保留，句尾标点与相邻网址仍能区分", () => {
  for (const value of ["https://example.com?x=甲、乙&y=2", "https://example.com/电影（预告）?lang=zh", "https://example.com/电影（预告）"]) {
    const { first, standalone } = parseMessageLinks(" " + value + "\n");
    assert.ok(standalone);
    assert.equal(first?.href, new URL(value).href);
  }
  assert.equal(parseMessageLinks("https://example.com/abc。").first?.href, "https://example.com/abc");
  assert.equal(parseMessageLinks("https://example.com/abc，谢谢").first?.href, "https://example.com/abc");
  const pair = parseMessageLinks("https://example.com/a，https://example.org/b");
  assert.deepEqual(pair.parts.flatMap(part => part.url?.href ?? []), ["https://example.com/a", "https://example.org/b"]);
});

test("混排消息中的中文括号、顿号和后续查询参数按原地址打开", () => {
  const url = "https://example.com/电影（预告）?x=甲、乙&lang=zh";
  const text = "链接在这（" + url + "），或 www.example.cn/电影（预告）。";
  const { parts } = parseMessageLinks(text);
  assert.deepEqual(parts.flatMap(part => part.url?.href ?? []), [
    new URL(url).href, new URL("https://www.example.cn/电影（预告）").href,
  ]);
  assert.equal(parts.map(part => part.text).join(""), text);
});

test("顿号可连接查询值中的中英文和数字，也可分隔相邻网址", () => {
  for (const value of ["甲、2", "A、B", "3、乙、C"]) {
    const url = "https://example.com/?x=" + value + "&lang=zh";
    const text = "链接 " + url + "，谢谢";
    const { parts, first } = parseMessageLinks(text);
    assert.equal(first?.href, new URL(url).href);
    assert.equal(parts.map(part => part.text).join(""), text);
  }
  const text = "参考 https://example.com/a、https://example.org/b、example.cn/c、";
  const { parts } = parseMessageLinks(text);
  assert.deepEqual(parts.flatMap(part => part.url?.href ?? []), [
    "https://example.com/a", "https://example.org/b", "https://example.cn/c",
  ]);
  assert.equal(parts.map(part => part.text).join(""), text);
});

test("抖音混排消息只在真实网址上创建链接，离线时使用作品署名", () => {
  const text = "3.38 复制打开抖音，看看【阿木的作品】登山日记 https://v.douyin.com/share_demo-1/ :5pm 05/02 GVL:/";
  const { parts, first, standalone } = parseMessageLinks(text);
  assert.ok(first && !standalone);
  assert.equal(linkSource(first, text), "抖音 · 阿木的作品");
  assert.equal(linkSource(first, ""), "抖音分享");
  assert.deepEqual(parts.map(part => part.text), [
    "3.38 复制打开抖音，看看【阿木的作品】登山日记 ",
    "https://v.douyin.com/share_demo-1/",
    " :5pm 05/02 GVL:/",
  ]);
  assert.equal(first.href, parts[1].text);
});

test("中英文标点、表情、换行及多个链接不会改变原文或点击目标", () => {
  const text = "📱看这里：https://example.com/wiki/a_(b)，还有（www.example.cn）。\nhttps://example.org/a,https://example.org/b！";
  const { parts, first, standalone } = parseMessageLinks(text);
  assert.equal(standalone, false);
  assert.equal(first?.href, "https://example.com/wiki/a_(b)");
  assert.equal(parts.map(part => part.text).join(""), text);
  assert.deepEqual(parts.flatMap(part => part.url?.href ?? []), [
    "https://example.com/wiki/a_(b)", "https://www.example.cn/", "https://example.org/a", "https://example.org/b",
  ]);
});

test("普通消息、非网页协议、邮箱和含凭据的地址保留为纯文本", () => {
  for (const text of [
    "明天见！", "ftp://example.org/", "file:///tmp/demo.pdf", "javascript:alert(1)",
    "name@example.com", "https://user:pass@example.com/", "<script>alert(1)</script>",
  ]) {
    const { parts, first, standalone } = parseMessageLinks(text);
    assert.deepEqual(parts, [{ text }]);
    assert.equal(first, undefined);
    assert.equal(standalone, false);
  }
});

test("局域网地址可手动打开，仿冒域名不会显示为抖音", () => {
  const lan = "http://192.168.1.3:8080/view";
  assert.equal(parseMessageLinks(lan).first?.href, lan);
  assert.equal(linkSource(new URL("https://notdouyin.com/"), ""), "notdouyin.com");
});
