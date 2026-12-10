import { Play, Reply } from "@lucide/vue";
import { invoke } from "@tauri-apps/api/core";
import { computed, defineComponent, ref, shallowRef, watch, type PropType } from "vue";
import { VuiButton, VuiProgress } from "vueui";
import type { NearbyMessage, NearbyThumbnail, NearbyTransfer } from "../../types/nearby";
import { fileToneClass, fileTypeIcon, formatBytes, transferProgress } from "./format";
import { link } from "./nearby-message";

export default defineComponent({
  name: "NearbyMessageRow",
  components: { Play, Reply, VuiButton, VuiProgress },
  props: {
    message: { type: Object as PropType<NearbyMessage>, required: true },
    transfer: Object as PropType<NearbyTransfer>,
    outgoing: Boolean,
    grouped: Boolean,
    highlighted: Boolean,
    fileLabel: { type: String, default: "" },
    actionLabel: String,
    actionPrimary: Boolean,
    actionDisabled: Boolean,
  },
  emits: {
    context: (_event: MouseEvent | KeyboardEvent, _message: NearbyMessage, _thumbnail: NearbyThumbnail | null) => true,
    jump: (_id: string | null) => true,
    link: (_url: string) => true,
    preview: (_thumbnail: NearbyThumbnail) => true,
    open: () => true,
    action: () => true,
    resize: (_element: HTMLElement) => true,
  },
  setup(props, { emit }) {
    const bubble = ref<HTMLElement | null>(null);
    const thumbnail = shallowRef<NearbyThumbnail | null>(null);
    const local = computed(() => props.transfer?.status === "complete");
    const iconComp = computed(() => fileTypeIcon(props.message.name));
    const toneClass = computed(() => fileToneClass(props.message.name));
    const url = computed(() => link(props.message));
    const kind = computed(() => thumbnail.value?.kind);
    const media = computed(() => kind.value === "image" || kind.value === "video");
    const dimensions = computed(() => {
      if (!thumbnail.value) return undefined;
      const { width, height } = thumbnail.value;
      const scale = Math.min(1, 300 / width, 260 / height);
      return { width: `${Math.round(width * scale)}px`, aspectRatio: `${width} / ${height}` };
    });
    const status = computed(() => props.transfer?.status ?? props.message.status);
    const offset = computed(() => props.transfer?.offset ?? props.message.offset);
    const running = computed(() => status.value === "running" || status.value === "accepted");
    const paused = computed(() => status.value === "paused" && offset.value > 0);
    const percent = computed(() => transferProgress({ offset: offset.value, size: props.message.size, status: "running" }));
    const progressing = computed(() => (running.value || paused.value) && offset.value < props.message.size);
    const rate = ref(0);

    let sampledAt = performance.now();
    watch([running, offset], ([active, current], [wasActive, previous], cleanup) => {
      const now = performance.now();
      if (!active || !wasActive || current <= previous) rate.value = 0;
      else {
        const instantaneous = ((current - previous) * 1000) / Math.max(250, now - sampledAt);
        rate.value = rate.value ? rate.value * 0.6 + instantaneous * 0.4 : instantaneous;
        const expire = window.setTimeout(() => { rate.value = 0; }, 4800);
        cleanup(() => window.clearTimeout(expire));
      }
      sampledAt = now;
    });

    // 附件下载完成并进入可视区域后才读取本机缩略图。
    const requestKey = computed(() => (
      local.value && props.message.kind === "file"
        ? `${props.message.id}:${props.message.name ?? ""}`
        : ""
    ));
    watch([bubble, requestKey], ([element, key], _, cleanup) => {
      thumbnail.value = null;
      if (!element || !key) return;
      let active = true;
      const observer = new IntersectionObserver((entries) => {
        if (!entries.some(({ isIntersecting }) => isIntersecting)) return;
        observer.disconnect();
        const { id, name } = props.message;
        void invoke<NearbyThumbnail | null>("nearby_thumbnail", { id, name: name ?? "" }).then((result) => {
          if (!active || key !== requestKey.value || !result || result.width <= 0 || result.height <= 0) return;
          emit("resize", element.closest<HTMLElement>(".nearby-message") ?? element);
          thumbnail.value = result;
        }).catch(() => {});
      }, { rootMargin: "100px" });
      observer.observe(element);
      cleanup(() => {
        active = false;
        observer.disconnect();
      });
    }, { flush: "post" });

    function keyMenu(event: KeyboardEvent) {
      if (event.key !== "ContextMenu" && !(event.shiftKey && event.key === "F10")) return;
      event.preventDefault();
      emit("context", event, props.message, thumbnail.value);
    }

    function openFile(event: MouseEvent) {
      if (local.value && !media.value && !(event.target as Element).closest("button")) emit("open");
    }

    return {
      bubble,
      thumbnail,
      iconComp,
      toneClass,
      url,
      media,
      dimensions,
      running,
      paused,
      progressing,
      percent,
      rate,
      formatBytes,
      keyMenu,
      openFile,
    };
  },
});
