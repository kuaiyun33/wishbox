import { ArrowUpRight, Link2, Play, Reply } from "@lucide/vue";
import { computed, defineComponent, ref, watch, type PropType } from "vue";
import { VuiButton, VuiProgress } from "vueui";
import type { NearbyMessage, NearbyThumbnail, NearbyTransfer } from "../../types/nearby";
import { fileToneClass, fileTypeIcon, formatBytes, transferProgress } from "./format";
import { linkSource, parseMessageLinks } from "./nearby-message";
import { useNearbyPreview } from "./useNearbyPreview";

export default defineComponent({
  name: "NearbyMessageRow",
  components: { ArrowUpRight, Link2, Play, Reply, VuiButton, VuiProgress },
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
    const local = computed(() => props.transfer?.status === "complete");
    /** 附件名称和引用片段不参与网页解析 */
    const body = computed(() => props.message.kind === "text" ? props.message.text ?? "" : "");
    /** 聊天原文与可点击的网页分段 */
    const links = computed(() => parseMessageLinks(body.value));
    /** 预览引起气泡高度变化前保留消息的滚动位置 */
    const { thumbnail, linkPreview } = useNearbyPreview(bubble, {
      file: () => local.value && props.message.kind === "file" ? props.message : null,
      link: () => links.value.first?.href,
      beforeShow: (element) => emit("resize", element.closest<HTMLElement>(".nearby-message") ?? element),
    });
    /** 单条网址保留原地址，混排消息在卡片中仅显示来源域名 */
    const card = computed(() => {
      const { first, standalone } = links.value;
      if (!first) return null;
      const preview = linkPreview.value;
      const title = preview?.title || linkSource(first, body.value);
      if (!standalone && title === first.host && !preview?.description && !preview?.image) return null;
      return {
        href: first.href,
        title,
        description: preview?.description !== title ? preview?.description : "",
        image: preview?.image,
        source: standalone ? body.value.trim() : first.host,
      };
    });
    const iconComp = computed(() => fileTypeIcon(props.message.name));
    const toneClass = computed(() => fileToneClass(props.message.name));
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

    /** 损坏的封面不影响标题和原链接 */
    function hideCover(event: Event) {
      if (event.target instanceof HTMLImageElement) event.target.hidden = true;
    }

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
      links,
      card,
      media,
      dimensions,
      running,
      paused,
      progressing,
      percent,
      rate,
      formatBytes,
      hideCover,
      keyMenu,
      openFile,
    };
  },
});
