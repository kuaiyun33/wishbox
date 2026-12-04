import type { RouteLocationRaw } from "vue-router";

/**
 * 截图翻译页里「设置」部分的元素 id，也是路由 hash 标记（#/snaptrans#snaptrans-settings）
 *
 * 注：不用 vue-router 的 scrollBehavior——它只滚 window（vue-router 5.4.0 dist/devtools-*.js scrollToPosition 里
 * window.scrollTo），而本应用滚动的是 AppShell 的 .app-shell__body（app-shell.less overflow: auto）。
 * SnaptransView 看到这个 hash 就自己 scrollIntoView，滚完把 hash 清掉，下次再触发才不是重复导航
 */
export const snaptransSettingsAnchor = "snaptrans-settings";

/** 打开截图翻译页并滚到设置部分（旧 /settings 重定向、settings://open "snaptrans"、通用设置弹窗链接共用） */
export const snaptransSettingsLocation: RouteLocationRaw = {
  path: "/snaptrans",
  hash: `#${snaptransSettingsAnchor}`,
};
