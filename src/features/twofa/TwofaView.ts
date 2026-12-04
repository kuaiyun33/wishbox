import { Copy, QrCode } from "@lucide/vue";
import { computed, defineComponent, useId } from "vue";
import { VuiAlert, VuiButton, VuiInput, VuiModalBody, VuiModalDialog, VuiModalHeader, VuiProgress } from "vueui";
import SettingsGroup from "../settings/SettingsGroup.vue";
import { maxTotpInputLength, totpPeriod } from "./totp";
import { useTwofa } from "./useTwofa";

export default defineComponent({
  components: { Copy, QrCode, SettingsGroup, VuiAlert, VuiButton, VuiInput, VuiModalBody, VuiModalDialog, VuiModalHeader, VuiProgress },
  setup() {
    const state = useTwofa();
    const secretInputId = useId();
    const errorId = useId();
    const formattedCode = computed(() => state.code.value.replace(/^(\d{3})(\d{3})$/, "$1 $2"));
    const remaining = computed(() => state.timeWindow.value.remaining);
    const remainingPercent = computed(() => remaining.value / totpPeriod * 100);
    const countdownColor = computed(() => remaining.value <= 5 ? "var(--app-warning)" : "var(--app-accent)");
    return { ...state, secretInputId, errorId, formattedCode, remaining, remainingPercent, countdownColor, maxTotpInputLength };
  },
});
