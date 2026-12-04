import { createRouter, createWebHashHistory } from "vue-router";
import { accountsPath, antigravityPath, browserPath, capturePath, twofaPath } from "../features/registry";

declare module "vue-router" {
  interface RouteMeta {
    title?: string;
    /** 原生遮罩和钉图窗口不渲染导航。 */
    bare?: boolean;
  }
}

const router = createRouter({
  history: createWebHashHistory(),
  routes: [
    { path: "/", redirect: capturePath },
    { path: capturePath, component: () => import("../features/snaptrans/SnaptransView.vue"), meta: { title: "截图翻译" } },
    { path: browserPath, component: () => import("../features/browser/BrowserView.vue"), meta: { title: "默认浏览器" } },
    { path: accountsPath, component: () => import("../features/accounts/AccountsView.vue"), meta: { title: "Codex 账号" } },
    { path: antigravityPath, component: () => import("../features/antigravity/AntigravityView.vue"), meta: { title: "Antigravity" } },
    { path: twofaPath, component: () => import("../features/twofa/TwofaView.vue"), meta: { title: "2FA 验证" } },
    { path: "/settings", component: () => import("../features/settings/GeneralSettingsView.vue"), meta: { title: "通用设置" } },
    { path: "/snaptrans/overlay", component: () => import("../features/snaptrans/OverlayView.vue"), meta: { bare: true, title: "截图翻译" } },
    { path: "/snaptrans/pin", component: () => import("../features/snaptrans/PinView.vue"), meta: { bare: true, title: "钉图" } },
    { path: "/:pathMatch(.*)*", redirect: capturePath },
  ],
});

router.afterEach(({ meta }) => {
  document.body.classList.toggle("app-bare", meta.bare === true);
  document.title = meta.title ? `${meta.title} · 随心百宝` : "随心百宝";
});

export default router;
