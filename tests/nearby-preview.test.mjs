import assert from "node:assert/strict";
import { mock, test } from "node:test";

let invoke;
mock.module("@tauri-apps/api/core", {
  exports: { invoke: (...args) => invoke(...args) },
});
const { loadLinkPreview } = await import("../src/features/nearby/useNearbyPreview.ts");

const preview = { title: "徒步指南", description: "路线图", image: null };

test("并发及页面重新进入合并同一网页，保留不同的查询参数", async () => {
  const requests = [];
  const first = Promise.withResolvers();
  invoke = (cmd, { link }) => {
    assert.equal(cmd, "nearby_link_preview");
    requests.push(link);
    return requests.length === 1 ? first.promise : Promise.resolve(preview);
  };
  const url = "https://example.org/read?id=1";
  const initial = loadLinkPreview(url + "#top");
  for (let i = 2; i <= 20; i++) await loadLinkPreview("https://example.org/read?id=" + i);
  const repeated = loadLinkPreview(url + "#more");
  first.resolve(preview);
  assert.deepEqual(await Promise.all([initial, repeated]), [preview, preview]);
  assert.equal(await loadLinkPreview(url), preview);
  assert.equal(requests.length, 20);
  assert.equal(requests[0], url);
  assert.equal(requests[1], "https://example.org/read?id=2");
});

test("临时失败不反复访问，冷却结束后允许重新获取并缓存", async (t) => {
  t.mock.timers.enable({ apis: ["Date"], now: 10000 });
  for (const failure of ["offline", "empty"]) {
    let calls = 0;
    invoke = async () => {
      if (++calls > 1) return preview;
      if (failure === "offline") throw new Error("离线");
      return null;
    };
    const url = "https://example.org/" + failure;
    assert.equal(await loadLinkPreview(url), null);
    t.mock.timers.tick(119999);
    assert.equal(await loadLinkPreview(url), null);
    assert.equal(calls, 1);
    t.mock.timers.tick(1);
    assert.equal(await loadLinkPreview(url), preview);
    assert.equal(await loadLinkPreview(url), preview);
    assert.equal(calls, 2);
  }
});

test("浏览多条无预览的消息不会挤掉已有的成功卡片，也不会立刻重试", async () => {
  const success = "https://example.org/saved";
  const urls = Array.from({ length: 50 }, (_, i) => "https://example.org/unavailable/" + i);
  let calls = 0;
  invoke = async (_, { link }) => {
    calls += 1;
    return link === success ? preview : null;
  };
  for (let pass = 0; pass < 2; pass++) {
    assert.equal(await loadLinkPreview(success), preview);
    for (const url of urls) assert.equal(await loadLinkPreview(url), null);
  }
  assert.equal(calls, 51);
});
