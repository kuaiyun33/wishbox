import { createRouter, createWebHashHistory } from "vue-router";
import {
  accountsPath,
  antigravityPath,
  autoLoginPath,
  browserPath,
  capturePath,
  codexServicePath,
  doubaoMediaPath,
  doubaoPojiaPath,
  memoPath,
  nearbyPath,
  twofaPath,
} from "../features/registry";

declare module "vue-router" {
  interface RouteMeta {
    title?: string;
    /** 原生遮罩和钉图窗口不渲染导航。 */
    bare?: boolean;
    /** 具有独立分栏的工具占满内容区。 */
    flushContent?: boolean;
  }
}

const router = createRouter({
  history: createWebHashHistory(),
  routes: [
    { path: "/", redirect: nearbyPath },
    { path: capturePath, component: () => import("../features/snaptrans/SnaptransView.vue"), meta: { title: "截图翻译" } },
    { path: nearbyPath, component: () => import("../features/nearby/NearbyView.vue"), meta: { title: "局域网传输", flushContent: true } },
    { path: memoPath, component: () => import("../features/memo/MemoView.vue"), meta: { title: "备忘录", flushContent: true } },
    { path: browserPath, component: () => import("../features/browser/BrowserView.vue"), meta: { title: "默认浏览器" } },
    { path: accountsPath, component: () => import("../features/accounts/AccountsView.vue"), meta: { title: "Codex 账号" } },
    { path: codexServicePath, component: () => import("../features/codex-service/CodexServiceView.vue"), meta: { title: "Codex 服务" } },
    { path: autoLoginPath, component: () => import("../features/auto-login/AutoLoginView.vue"), meta: { title: "Codex 登录" } },
    { path: antigravityPath, component: () => import("../features/antigravity/AntigravityView.vue"), meta: { title: "Antigravity" } },
    { path: doubaoMediaPath, component: () => import("../features/doubao-media/DoubaoMediaView.vue"), meta: { title: "豆包媒体网关" } },
    { path: doubaoPojiaPath, component: () => import("../features/doubao-pojia/DoubaoPojiaView.vue"), meta: { title: "豆包破甲" } },
    { path: twofaPath, component: () => import("../features/twofa/TwofaView.vue"), meta: { title: "2FA 验证" } },
    { path: "/settings", component: () => import("../features/settings/GeneralSettingsView.vue"), meta: { title: "通用设置" } },
    { path: "/snaptrans/overlay", component: () => import("../features/snaptrans/OverlayView.vue"), meta: { bare: true, title: "截图翻译" } },
    { path: "/snaptrans/pin", component: () => import("../features/snaptrans/PinView.vue"), meta: { bare: true, title: "钉图" } },
    { path: "/:pathMatch(.*)*", redirect: nearbyPath },
  ],
});

router.afterEach(({ meta }) => {
  document.body.classList.toggle("app-bare", meta.bare === true);
  document.title = meta.title ? `${meta.title} · 随心百宝` : "随心百宝";
});

export default router;
