import { createPinia } from "pinia";
import { createApp } from "vue";
import { configure, loadIconSprite } from "vueui";
import lucideSprite from "vueui/lucideicon.svg?url";
import statusSprite from "vueui/statusicon.svg?url";
import qingSprite from "vueui/qingicon.svg?url";
import "vueui/style.css";
import App from "./App.vue";
import router from "./router";
import { useThemeStore } from "./stores/theme";
import "./styles/app.css";
import "./styles/scrollbars.css";

const app = createApp(App);
const pinia = createPinia();
app.use(pinia);
configure({ lang: "zh-CN" });

void loadIconSprite([statusSprite, qingSprite, lucideSprite]);
useThemeStore(pinia).install();
app.use(router);
void router.isReady().then(() => app.mount("#app"));
