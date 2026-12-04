import { computed, defineComponent, ref, useId, watch } from "vue";
import { VuiCheckbox, VuiModalBody, VuiModalDialog, VuiModalFooter, VuiModalHeader } from "vueui";
import { useDialogHost } from "./app-dialog-state";

export default defineComponent({
  components: { VuiCheckbox, VuiModalBody, VuiModalDialog, VuiModalFooter, VuiModalHeader },
  setup() {
    const { current, open, finish } = useDialogHost();
    const descriptionId = useId();
    const overlayStyle = { zIndex: "var(--app-dialog-layer)" };
    const acknowledged = ref(false);
    const canConfirm = computed(() => !current.value?.acknowledgment || acknowledged.value);
    watch(current, () => { acknowledged.value = false; }, { flush: "sync" });
    const buttons = computed(() => {
      const request = current.value;
      if (!request) return [];
      return [
        ...(request.resolve ? [{ key: "cancel", children: "取消", onClick: () => finish(false) }] : []),
        {
          key: "ok",
          children: request.okText,
          type: request.danger ? "danger" : "primary",
          disabled: !canConfirm.value,
          onClick: () => { if (canConfirm.value) finish(true); },
        },
      ];
    });

    function onOpenChange(visible: boolean): void {
      if (!visible) finish(false);
    }

    return { acknowledged, buttons, current, descriptionId, onOpenChange, open, overlayStyle };
  },
});
