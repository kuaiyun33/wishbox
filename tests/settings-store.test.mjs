import assert from "node:assert/strict";
import { mock, test } from "node:test";
import { createPinia } from "pinia";

let invoke;
let publish;
mock.module("@tauri-apps/api/core", {
  exports: { invoke: (...args) => invoke(...args) },
});
mock.module("@tauri-apps/api/event", {
  exports: {
    listen: async (event, handler) => {
      assert.equal(event, "settings://changed");
      publish = (payload) => handler({ payload });
      return () => {};
    },
  },
});
const { useSettingsStore } = await import("../src/stores/settings.ts");

function snapshot(general = {}) {
  return {
    general: {
      hideDock: false,
      showMenuBarIcon: true,
      hideDockOnClose: false,
      hideDockOnLogin: false,
      showHomeOnLaunch: true,
      ...general,
    },
    hotkeys: {},
    warnings: [],
  };
}

test("合并并发读取，迟到的快照不覆盖原生更新", async () => {
  const store = useSettingsStore(createPinia());
  await store.listenChanges();
  const response = Promise.withResolvers();
  let requests = 0;
  invoke = (command) => {
    assert.equal(command, "settings_load");
    requests += 1;
    return response.promise;
  };

  const reads = [store.load(), store.load()];
  assert.equal(requests, 1);
  assert.equal(store.loading, true);
  publish(snapshot({ hideDockOnClose: true }));
  response.resolve(snapshot());

  for (const result of await Promise.all(reads)) {
    assert.equal(result.general.hideDockOnClose, true);
  }
  assert.equal(store.loading, false);
});

test("通用设置写入锁不随页面重建，下一次写入保留前一次改动", async () => {
  const pinia = createPinia();
  const firstPage = useSettingsStore(pinia);
  invoke = async () => snapshot();
  await firstPage.load();
  const response = Promise.withResolvers();
  const writes = [];
  invoke = (command, { general }) => {
    assert.equal(command, "settings_set_general");
    writes.push(general);
    return writes.length === 1 ? response.promise : Promise.resolve(snapshot(general));
  };

  const firstWrite = firstPage.saveGeneral("hideDockOnClose", true);
  const reopenedPage = useSettingsStore(pinia);
  assert.equal(reopenedPage.generalPending, "hideDockOnClose");
  await reopenedPage.saveGeneral("hideDockOnLogin", true);
  assert.equal(writes.length, 1);

  response.resolve(snapshot(writes[0]));
  await firstWrite;
  assert.equal(reopenedPage.generalPending, null);
  await reopenedPage.saveGeneral("hideDockOnLogin", true);
  assert.equal(writes.length, 2);
  assert.equal(writes[1].hideDockOnClose, true);
  assert.equal(writes[1].hideDockOnLogin, true);
});
