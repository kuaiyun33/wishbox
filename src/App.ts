import { defineComponent } from "vue";
import { RouterView } from "vue-router";
import { VuiMessageWrapper } from "vueui";
import AppDialog from "./components/AppDialog.vue";
import AppShell from "./layouts/AppShell.vue";

export default defineComponent({ components: { AppDialog, AppShell, RouterView, VuiMessageWrapper } });
