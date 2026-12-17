import {
  ArrowDown,
  ArrowDownLeft,
  ArrowUpRight,
  ChevronRight,
  CircleAlert,
  Copy,
  Eye,
  Folder,
  Image,
  Link2,
  MessageSquare,
  PanelLeftClose,
  PanelLeftOpen,
  PanelRight,
  Paperclip,
  QrCode,
  RefreshCw,
  Reply,
  Search,
  Send,
  Smile,
  Trash2,
  X,
} from "@lucide/vue";
import { invoke, isTauri } from "@tauri-apps/api/core";
import type { UnlistenFn } from "@tauri-apps/api/event";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { computed, defineComponent, nextTick, onBeforeUnmount, onMounted, ref, shallowRef, watch } from "vue";
import {
  useContextMenu,
  VuiAlert,
  VuiButton,
  VuiContextMenuBase,
  VuiContextMenuItem,
  VuiContextMenuSeparator,
  VuiDrawer,
  VuiDrawerBody,
  VuiDrawerHeader,
  VuiEmpty,
  VuiInput,
  VuiModalBody,
  VuiModalDialog,
  VuiModalFooter,
  VuiModalHeader,
  VuiPopover,
  VuiProgress,
  VuiSelect,
  VuiSkeleton,
  VuiSwitch,
  VuiTag,
  type SelectValue,
} from "vueui";
import { useNearbyStore } from "../../stores/nearby";
import { useThemeStore } from "../../stores/theme";
import type { NearbyComputer, NearbyMessage, NearbyThumbnail } from "../../types/nearby";
import { notify } from "../../utils/notify";
import SettingsGroup from "../settings/SettingsGroup.vue";
import SettingsRow from "../settings/SettingsRow.vue";
import {
  fileToneClass,
  fileTypeIcon,
  formatBytes,
  formatDate,
  memberDeviceIcon,
  memberRoleLabel,
  messageSnippet,
  statusLabels,
  transferProgress,
  transferStatusColor,
  type NearbyHistoryFilter,
  type NearbySection,
  type NearbyTransferFilter,
} from "./format";
import NearbyActivityDrawer from "./NearbyActivityDrawer.vue";
import NearbyFileThumb from "./NearbyFileThumb.vue";
import NearbyJoinDrawer from "./NearbyJoinDrawer.vue";
import NearbyMessageRow from "./NearbyMessageRow.vue";
import NearbyNavPanel from "./NearbyNavPanel.vue";
import NearbyPreviewLightbox, { type NearbyPreviewState } from "./NearbyPreviewLightbox.vue";
import { timeDivider } from "./nearby-message";
import { provideNearbyPreviews } from "./useNearbyPreview";

const receivePreferences = [
  { id: "autoReceive", title: "自动接收所有文件", detail: "收到群组中的新文件时自动开始下载" },
  { id: "sound", title: "消息提示音", detail: "收到新消息或文件时播放系统提示音" },
  { id: "notification", title: "后台通知", detail: "窗口切至后台时发送桌面通知提醒" },
] as const;

const sectionTitles: Record<NearbySection, string> = {
  chat: "共享群组",
  transfers: "传输任务",
  history: "历史记录",
  members: "群成员",
  settings: "传输设置",
};

const transferFilters: readonly { id: NearbyTransferFilter; name: string }[] = [
  { id: "all", name: "全部" },
  { id: "active", name: "进行中" },
  { id: "done", name: "已完成" },
  { id: "failed", name: "异常" },
];

const historyFilters: readonly { id: NearbyHistoryFilter; name: string }[] = [
  { id: "all", name: "全部" },
  { id: "text", name: "文字" },
  { id: "file", name: "文件" },
];

const emojis = [
  "😀", "😂", "😊", "🥹", "👍", "👌",
  "❤️", "🎉", "🔥", "✅", "🙏", "🤝",
  "👀", "🤔", "📎", "📁", "🚀", "💡",
];

type PendingFile = { id: string; name: string; path?: string; image?: Blob };
type FileAction = "accept" | "pause" | "resume" | "retry" | "cancel";
/** 已传输到本机的附件操作 */
type LocalAction = "open" | "reveal" | "save" | "preview";

const messageMenuId = "nearby-message-menu";
const transferActionLabels: Record<FileAction, string> = {
  accept: "接收", pause: "暂停", resume: "继续", retry: "重试", cancel: "取消",
};

/** 原生历史接口单页返回的消息数，与 nearby/wire.rs 的 PAGE 对应。 */
const historyPageSize = 60;

/** 图片和摄像头帧共用同一套二维码解码缩放规则。 */
function readInvitationFrame(
  context: CanvasRenderingContext2D,
  image: CanvasImageSource,
  width: number,
  height: number,
  decode: typeof import("jsqr")["default"],
) {
  const scale = Math.min(1, 1600 / Math.max(width, height));
  const frameWidth = Math.max(1, Math.round(width * scale));
  const frameHeight = Math.max(1, Math.round(height * scale));
  if (context.canvas.width !== frameWidth) context.canvas.width = frameWidth;
  if (context.canvas.height !== frameHeight) context.canvas.height = frameHeight;
  context.drawImage(image, 0, 0, frameWidth, frameHeight);
  const code = decode(context.getImageData(0, 0, frameWidth, frameHeight).data, frameWidth, frameHeight)?.data;
  return code?.startsWith("JC1|") ? code : null;
}

export default defineComponent({
  name: "NearbyView",
  components: {
    ArrowDown,
    ArrowDownLeft,
    ArrowUpRight,
    ChevronRight,
    CircleAlert,
    Copy,
    Eye,
    Folder,
    Image,
    Link2,
    MessageSquare,
    PanelLeftClose,
    PanelLeftOpen,
    PanelRight,
    Paperclip,
    QrCode,
    RefreshCw,
    Reply,
    Search,
    Send,
    Smile,
    Trash2,
    X,
    NearbyActivityDrawer,
    NearbyFileThumb,
    NearbyJoinDrawer,
    NearbyMessageRow,
    NearbyNavPanel,
    NearbyPreviewLightbox,
    SettingsGroup,
    SettingsRow,
    VuiAlert,
    VuiButton,
    VuiContextMenuBase,
    VuiContextMenuItem,
    VuiContextMenuSeparator,
    VuiDrawer,
    VuiDrawerBody,
    VuiDrawerHeader,
    VuiEmpty,
    VuiInput,
    VuiModalBody,
    VuiModalDialog,
    VuiModalFooter,
    VuiModalHeader,
    VuiPopover,
    VuiProgress,
    VuiSelect,
    VuiSkeleton,
    VuiSwitch,
    VuiTag,
  },
  setup() {
    const store = useNearbyStore();
    const theme = useThemeStore();
    const contextMenu = useContextMenu({ id: messageMenuId });
    const desktop = isTauri();
    const section = ref<NearbySection>("chat");
    const isNarrow = ref(false);
    const railCollapsed = ref(false);
    const navDrawerOpen = ref(false);
    const drawerOpen = ref(false);

    const root = ref<HTMLElement | null>(null);
    const timeline = ref<HTMLElement | null>(null);
    const editor = ref<HTMLTextAreaElement | null>(null);
    const qrVideo = ref<HTMLVideoElement | null>(null);

    const cameraActive = ref(false);
    const showJoin = ref(false);
    const invitation = ref("");
    const deviceName = ref("Wishbox Mac");
    const joinBusy = ref(false);
    const waiting = ref(false);
    const joinError = ref("");
    const computers = ref<NearbyComputer[]>([]);
    const scanning = ref(false);
    const scanError = ref("");

    const pending = ref<PendingFile[]>([]);
    const text = ref("");
    const reply = ref<NearbyMessage | null>(null);
    const sendBusy = ref(false);
    const fileBusy = ref(new Set<string>());
    const drag = ref(false);
    const emojiOpen = ref(false);
    const unread = ref(0);
    const atBottom = ref(true);
    const highlighted = ref("");
    const query = ref("");
    const historyFilter = ref<NearbyHistoryFilter>("all");
    const historySender = ref("");
    const transferFilter = ref<NearbyTransferFilter>("all");
    const confirmation = ref<{ title: string; detail: string; run: () => Promise<void> } | null>(null);
    const confirmBusy = ref(false);
    const preview = shallowRef<NearbyPreviewState | null>(null);
    const previewPath = ref("");
    const menuTarget = shallowRef<{ id: string; thumbnail: NearbyThumbnail | null } | null>(null);
    const menuMessage = computed(() => store.messages.find((item) => item.id === menuTarget.value?.id));
    const renameValue = ref("");

    const connected = computed(() => store.status === "online");
    const profile = computed(() => store.settings.profile);
    /** 当前群组内的附件缩略图读取方法 */
    const loadThumbnail = provideNearbyPreviews(() => profile.value?.serverId);
    const selfMemberName = computed(() => store.members.find((member) => member.isSelf)?.name ?? "");
    const currentSectionTitle = computed(() => sectionTitles[section.value]);

    const endpoint = computed(() => {
      if (!profile.value) return "";
      const { host, port } = profile.value;
      return host.includes(":") ? `[${host}]:${port}` : `${host}:${port}`;
    });

    const onlineLabel = computed(() => {
      if (store.status === "connecting") return "正在连接…";
      if (!connected.value) return profile.value ? "连接中断" : "尚未加入";
      return `${store.onlineCount}/${store.members.length} 在线`;
    });

    const canSubmit = computed(() => connected.value && !sendBusy.value && Boolean(text.value.trim() || pending.value.length));
    const chatRows = computed(() => store.messages.map((message, index, messages) => {
      const previous = messages[index - 1];
      const divider = !previous || Date.parse(message.createdAt) - Date.parse(previous.createdAt) >= 300_000;
      const transfer = store.byTransferId.get(message.id);
      return {
        message,
        time: divider ? timeDivider(message, previous) : "",
        grouped: !divider && previous?.senderId === message.senderId,
        outgoing: message.senderId === profile.value?.deviceId,
        transfer,
        action: fileActions(message)[0],
      };
    }));
    const activeTransfers = computed(() => store.transfers.filter((item) => ["running", "waiting", "paused"].includes(item.status)));
    const latestFiles = computed(() => store.messages.filter((item) => item.kind === "file" && item.status === "complete").slice(-8).reverse());

    const transferCounts = computed<Record<NearbyTransferFilter, number>>(() => {
      let active = 0;
      let done = 0;
      let failed = 0;
      for (const item of store.transfers) {
        if (item.status === "running" || item.status === "waiting" || item.status === "paused") active += 1;
        else if (item.status === "complete") done += 1;
        else if (item.status === "cancelled" || item.status === "failed") failed += 1;
      }
      return { all: store.transfers.length, active, done, failed };
    });

    const transferRows = computed(() => store.transfers.filter((item) => {
      if (transferFilter.value === "active") return ["running", "waiting", "paused"].includes(item.status);
      if (transferFilter.value === "done") return item.status === "complete";
      if (transferFilter.value === "failed") return ["cancelled", "failed"].includes(item.status);
      return true;
    }));

    const senderSelectOptions = computed(() => {
      const senders = new Map(store.messages.map((item) => [item.senderId, item.senderName]));
      for (const member of store.members) senders.set(member.id, member.name);
      const sorted = [...senders].sort((left, right) => left[1].localeCompare(right[1], "zh-CN"));
      return [{ label: "全部成员", value: "__all__" }, ...sorted.map(([value, label]) => ({ label, value }))];
    });

    const historyRows = computed(() => {
      const search = query.value.trim().toLocaleLowerCase();
      return [...store.messages].reverse().filter((item) => (
        (historyFilter.value === "all" || historyFilter.value === item.kind) &&
        (!historySender.value || historySender.value === item.senderId) &&
        `${item.senderName} ${messageSnippet(item)}`.toLocaleLowerCase().includes(search)
      ));
    });

    let unlisten: UnlistenFn | undefined;
    let resizeObserver: ResizeObserver | undefined;
    let cameraStream: MediaStream | null = null;
    let cameraEpoch = 0;
    let cameraTimer = 0;
    let joinTimer = 0;
    let disposed = false;
    let messageId = "";
    let previousPayload = "";
    let searchEpoch = 0;
    let highlightTimer = 0;
    let previewRequest = 0;
    let lastScrollTop = 0;

    async function report(run: () => Promise<unknown>) {
      try {
        await run();
      } catch (error) {
        notify.error(String(error));
      }
    }

    function selectSection(next: NearbySection) {
      section.value = next;
      navDrawerOpen.value = false;
    }

    function toggleRail() {
      if (isNarrow.value) {
        navDrawerOpen.value = !navDrawerOpen.value;
      } else {
        railCollapsed.value = !railCollapsed.value;
      }
    }

    function openJoin() {
      navDrawerOpen.value = false;
      showJoin.value = true;
    }

    function openHistorySearch() {
      section.value = "history";
      navDrawerOpen.value = false;
      void nextTick(() => root.value?.querySelector<HTMLInputElement>(".nb-history-bar__search input")?.focus());
    }

    function onSenderFilterChange(value: SelectValue) {
      if (typeof value !== "string") return;
      historySender.value = value === "__all__" ? "" : value;
    }

    function setQrVideo(el: HTMLVideoElement | null) {
      qrVideo.value = el;
    }

    function onContextMenuVisibility(visible: boolean) {
      if (!visible) menuTarget.value = null;
    }

    function onContextMenuDelete(payload: { event?: Event }) {
      if (menuMessage.value) deleteMessage(menuMessage.value, payload.event);
    }

    function resizeEditor() {
      const el = editor.value;
      if (!el) return;
      el.style.height = "auto";
      el.style.height = `${Math.min(116, Math.max(36, el.scrollHeight))}px`;
    }

    function updateScroll() {
      if (!timeline.value) return;
      const { scrollHeight, scrollTop, clientHeight } = timeline.value;
      const movingUp = scrollTop < lastScrollTop;
      lastScrollTop = scrollTop;
      atBottom.value = scrollHeight - scrollTop - clientHeight < 120;
      if (atBottom.value) unread.value = 0;
      if (movingUp && scrollTop <= 64) void older();
    }

    async function scrollLatest() {
      await nextTick();
      if (timeline.value) {
        timeline.value.scrollTop = timeline.value.scrollHeight;
        lastScrollTop = timeline.value.scrollTop;
      }
      atBottom.value = true;
      unread.value = 0;
    }

    watch(text, () => {
      void nextTick(resizeEditor);
    });

    watch(() => store.messages, (messages, previous) => {
      const last = previous[previous.length - 1];
      const newest = messages[messages.length - 1];
      if (!newest || (last && newest.sequence <= last.sequence)) return;
      if (section.value === "chat" && (atBottom.value || !last)) void scrollLatest();
      else if (last) unread.value += messages.filter((message) => message.sequence > last.sequence).length;
    });

    watch(section, (value) => {
      if (menuTarget.value) contextMenu.hideAll();
      if (value === "chat") {
        void scrollLatest();
        void nextTick(resizeEditor);
      }
    });

    watch(menuMessage, (message) => {
      if (!message && menuTarget.value) contextMenu.hideAll();
    });

    watch(selfMemberName, (name) => {
      if (name) renameValue.value = name;
    }, { immediate: true });

    watch(() => profile.value?.deviceId, () => {
      closePreview();
      section.value = "chat";
      drawerOpen.value = false;
      historySender.value = "";
      pending.value = [];
      text.value = "";
      reply.value = null;
      unread.value = 0;
    });

    async function older() {
      if (!connected.value || !store.hasMore || store.loadingHistory || !timeline.value) return;
      const list = timeline.value;
      const top = list.getBoundingClientRect().top;
      const anchor = [...list.querySelectorAll(".nearby-message")].find((node) => node.getBoundingClientRect().bottom > top);
      const previousOffset = anchor?.getBoundingClientRect().top;
      const previousHeight = list.scrollHeight;
      await report(store.loadOlder);
      await nextTick();
      if (timeline.value !== list) return;
      list.scrollTop += anchor?.isConnected && previousOffset !== undefined
        ? anchor.getBoundingClientRect().top - previousOffset
        : list.scrollHeight - previousHeight;
    }

    function preserveTimeline(element: HTMLElement) {
      const list = timeline.value;
      if (!list) return;
      if (atBottom.value) {
        void scrollLatest();
      } else if (element.getBoundingClientRect().bottom <= list.getBoundingClientRect().top) {
        const height = element.offsetHeight;
        void nextTick(() => {
          if (timeline.value === list && element.isConnected) list.scrollTop += element.offsetHeight - height;
        });
      }
    }

    /** 搜索遍历群组历史页，输入变化时中止当前查找。 */
    async function searchAll() {
      const current = ++searchEpoch;
      await report(async () => {
        while (!disposed && current === searchEpoch && store.hasMore && connected.value) {
          if (store.loadingHistory) {
            await new Promise<void>((resolve) => window.setTimeout(resolve, 100));
            continue;
          }
          await store.loadOlder();
        }
      });
    }

    watch([query, historyFilter, historySender, section, connected], ([term, filter, sender, page, online]) => {
      searchEpoch += 1;
      if (page === "history" && online && (term.trim() || filter !== "all" || sender)) void searchAll();
    });

    async function jump(id: string | null) {
      if (!id) return;
      await report(async () => {
        while (connected.value && store.hasMore && !store.messages.some((item) => item.id === id)) {
          if (store.loadingHistory) {
            await new Promise<void>((resolve) => window.setTimeout(resolve, 100));
          } else {
            await store.loadOlder();
          }
          if (disposed) return;
        }
        if (!store.messages.some((item) => item.id === id)) {
          notify.info("原消息已删除或不可用");
          return;
        }
        section.value = "chat";
        await nextTick();
        await nextTick();
        document.getElementById(`nearby-msg-${id}`)?.scrollIntoView({ block: "center", behavior: "smooth" });
        highlighted.value = id;
        window.clearTimeout(highlightTimer);
        highlightTimer = window.setTimeout(() => { highlighted.value = ""; }, 1800);
      });
    }

    function handleDrawerFileClick(message: NearbyMessage) {
      drawerOpen.value = false;
      if (store.byTransferId.get(message.id)?.status === "complete") {
        void openPreview(message);
      } else {
        void jump(message.id);
      }
    }

    function addPaths(paths: string[]) {
      const existing = new Set(pending.value.map((item) => item.path));
      for (const path of paths) {
        if (existing.has(path)) continue;
        existing.add(path);
        pending.value.push({ id: crypto.randomUUID(), path, name: path.slice(path.lastIndexOf("/") + 1) || path });
      }
    }

    async function chooseFiles(folder = false) {
      await report(async () => addPaths(await invoke<string[]>("nearby_choose_files", { folder })));
    }

    function addImage(image: Blob) {
      if (image.size > 16 * 1024 * 1024) {
        notify.warning("请将超过 16 MiB 的图片作为文件发送");
        return;
      }
      pending.value.push({
        id: crypto.randomUUID(),
        name: `截图-${new Date().toISOString().replace(/[T:.]/g, "-").slice(0, 19)}.png`,
        image,
      });
    }

    function paste(event: ClipboardEvent) {
      if (!connected.value || sendBusy.value) return;
      const image = [...(event.clipboardData?.files ?? [])].find((file) => file.type.startsWith("image/"));
      if (!image) return;
      event.preventDefault();
      addImage(image);
    }

    async function chooseClipboardImage() {
      await report(async () => {
        try {
          const items = await navigator.clipboard.read();
          for (const item of items) {
            const type = item.types.find((value) => value.startsWith("image/"));
            if (type) {
              addImage(await item.getType(type));
              return;
            }
          }
        } catch {
          editor.value?.focus();
          notify.info("在输入框按 ⌘V 粘贴剪贴板中的截图");
          return;
        }
        notify.info("剪贴板中没有截图");
      });
    }

    async function pasteInvitation() {
      try {
        const clip = (await navigator.clipboard.readText()).trim();
        if (!clip) {
          notify.info("剪贴板为空");
          return;
        }
        invitation.value = clip;
        joinError.value = "";
      } catch {
        notify.info("请在输入框内按 ⌘V 粘贴邀请串");
      }
    }

    async function pngData(image: Blob) {
      const bitmap = await createImageBitmap(image);
      try {
        if (bitmap.width * bitmap.height > 40_000_000) throw new Error("图片尺寸过大，请作为文件发送");
        const canvas = document.createElement("canvas");
        canvas.width = bitmap.width;
        canvas.height = bitmap.height;
        canvas.getContext("2d")?.drawImage(bitmap, 0, 0);
        return canvas.toDataURL("image/png").split(",")[1];
      } finally {
        bitmap.close();
      }
    }

    async function send(onlyFiles = false) {
      if (!canSubmit.value) return;
      const body = onlyFiles ? "" : text.value.trim();
      const target = reply.value?.id ?? null;
      sendBusy.value = true;
      try {
        if (body) {
          const payload = JSON.stringify({ body, target });
          if (previousPayload !== payload) {
            previousPayload = payload;
            messageId = crypto.randomUUID();
          }
          await invoke("nearby_send_text", { id: messageId, text: body, replyToId: target });
          previousPayload = "";
          text.value = "";
        }
        for (const item of [...pending.value]) {
          const args = { id: item.id, replyToId: target };
          if (item.image) {
            await invoke("nearby_send_image", { ...args, name: item.name, pngBase64: await pngData(item.image) });
          } else {
            await invoke("nearby_send_file", { ...args, path: item.path });
          }
          pending.value = pending.value.filter(({ id }) => id !== item.id);
        }
        reply.value = null;
        await store.refreshTransfers();
        await scrollLatest();
      } catch (error) {
        notify.error(String(error));
      } finally {
        sendBusy.value = false;
      }
    }

    function startReply(message: NearbyMessage) {
      reply.value = message;
      section.value = "chat";
      void nextTick(() => editor.value?.focus());
    }

    function insertEmoji(emoji: string) {
      const start = editor.value?.selectionStart ?? text.value.length;
      const end = editor.value?.selectionEnd ?? start;
      text.value = text.value.slice(0, start) + emoji + text.value.slice(end);
      emojiOpen.value = false;
      void nextTick(() => {
        editor.value?.focus();
        editor.value?.setSelectionRange(start + emoji.length, start + emoji.length);
      });
    }

    function composerKey(event: KeyboardEvent) {
      if (event.key === "Escape") {
        reply.value = null;
        emojiOpen.value = false;
      }
      if (event.key !== "Enter" || event.shiftKey || event.isComposing) return;
      event.preventDefault();
      void send();
    }

    async function copy(value: string) {
      if (!value) return;
      await report(async () => {
        const result = await invoke<{ applied: boolean }>("snaptrans_write_clipboard", { text: value });
        if (!result.applied) throw new Error("剪贴板写入失败");
        notify.success("已复制");
      });
    }

    function fileActions(message: NearbyMessage): FileAction[] {
      if (message.kind !== "file") return [];
      const local = store.byTransferId.get(message.id);
      if (!local) return message.status === "complete" ? ["accept"] : [];
      switch (local.status) {
        case "running": return ["pause", "cancel"];
        case "paused": return ["resume", "cancel"];
        case "waiting": return ["cancel"];
        case "failed": return ["retry", "cancel"];
        case "cancelled": return local.upload ? [] : ["retry"];
        default: return [];
      }
    }

    function fileAction(id: string, action: FileAction) {
      return report(async () => {
        if (fileBusy.value.has(id)) return;
        fileBusy.value.add(id);
        try {
          await invoke("nearby_file_action", { id, action });
          await store.refreshTransfers();
        } finally {
          fileBusy.value.delete(id);
        }
      });
    }

    function localAction(id: string, action: LocalAction) {
      return report(async () => {
        if (action === "preview") {
          await invoke("nearby_quick_look", { id });
        } else if (action === "save") {
          if (await invoke<boolean>("nearby_save_file", { id })) notify.success("附件已另存");
        } else {
          await invoke("nearby_open_file", { id, reveal: action === "reveal" });
        }
      });
    }

    const previewableMessages = computed(() => store.messages.filter((item) => (
      item.kind === "file" && store.byTransferId.get(item.id)?.status === "complete"
    )));
    const previewIndex = computed(() => (
      preview.value ? previewableMessages.value.findIndex((item) => item.id === preview.value?.message.id) : -1
    ));

    function revokePreviewUrl(url?: string) {
      if (url?.startsWith("blob:")) URL.revokeObjectURL(url);
    }

    function decodePreviewBlobUrl(result: { mime: string; data: string }) {
      const data = Uint8Array.from(atob(result.data), (char) => char.charCodeAt(0));
      return URL.createObjectURL(new Blob([data], { type: result.mime }));
    }

    function closePreview() {
      previewRequest += 1;
      revokePreviewUrl(preview.value?.url);
      preview.value = null;
      previewPath.value = "";
    }

    /** 优先秒开缩略图，同时异步升级为原图或内嵌可播放视频流，避免白底小图模糊预览。 */
    async function openPreview(message: NearbyMessage, thumbnail?: NearbyThumbnail) {
      closePreview();
      const request = previewRequest;
      await report(async () => {
        const args = { id: message.id };
        const current = () => request === previewRequest && store.messages.some((item) => item.id === message.id);
        const initialThumb = thumbnail ?? await loadThumbnail(message);
        if (!current()) return;
        if (initialThumb) {
          preview.value = {
            message,
            url: `data:image/png;base64,${initialThumb.data}`,
            kind: initialThumb.kind,
            playableVideo: false,
            isOriginal: false,
            thumbnail: initialThumb,
          };
        }

        const [fullMedia, path] = await Promise.all([
          invoke<{ mime: string; data: string } | null>("nearby_preview", args).catch(() => null),
          invoke<string>("nearby_file_path", args).catch(() => ""),
        ]);
        if (!current()) return;

        if (fullMedia) {
          const nextUrl = decodePreviewBlobUrl(fullMedia);
          const isVideo = fullMedia.mime.startsWith("video/");
          revokePreviewUrl(preview.value?.url);
          preview.value = {
            message,
            url: nextUrl,
            kind: isVideo ? "video" : "image",
            playableVideo: isVideo,
            isOriginal: true,
            thumbnail: initialThumb,
          };
        } else if (!initialThumb) {
          await invoke("nearby_quick_look", args);
          return;
        }
        previewPath.value = path;
      });
    }

    function stepPreview(delta: number) {
      const list = previewableMessages.value;
      if (list.length <= 1 || previewIndex.value < 0) return;
      const next = list[(previewIndex.value + delta + list.length) % list.length];
      if (next) void openPreview(next);
    }

    function previewAction(action: "open" | "reveal" | "save") {
      if (preview.value) void localAction(preview.value.message.id, action);
    }

    function replyFromPreview() {
      const target = preview.value?.message;
      if (!target) return;
      closePreview();
      startReply(target);
    }

    function deleteFromPreview(event: MouseEvent) {
      const target = preview.value?.message;
      if (!target) return;
      closePreview();
      deleteMessage(target, event);
    }

    function openMessageMenu(event: MouseEvent | KeyboardEvent, message: NearbyMessage, thumbnail: NearbyThumbnail | null) {
      menuTarget.value = { id: message.id, thumbnail };
      const anchor = event.currentTarget instanceof HTMLElement ? event.currentTarget.getBoundingClientRect() : null;
      contextMenu.show({
        event,
        position: event instanceof KeyboardEvent && anchor ? { x: anchor.left, y: anchor.bottom } : undefined,
      });
    }

    function copyFilePath(id: string) {
      return report(async () => copy(await invoke<string>("nearby_file_path", { id })));
    }

    function messageFileLabel(message: NearbyMessage) {
      const local = store.byTransferId.get(message.id);
      const outgoing = message.senderId === profile.value?.deviceId;
      if (local?.status === "complete") return outgoing ? "已共享" : "已完成";
      if (local?.status === "running") return local.offset >= local.size ? "校验中" : local.upload ? "发送中" : "接收中";
      if (local) return statusLabels[local.status];
      if (message.status === "accepted") return message.offset >= message.size ? "校验中" : "上传中";
      return message.status === "complete" ? outgoing ? "已共享" : "可下载" : statusLabels[message.status];
    }

    function deleteMessage(message: NearbyMessage, event?: Event) {
      const run = () => invoke<void>("nearby_delete", { id: message.id });
      if ((event instanceof MouseEvent || event instanceof KeyboardEvent) && event.shiftKey) {
        void report(run);
        return;
      }
      confirmation.value = {
        title: "删除此消息",
        detail: "删除会同步到群组内的所有设备。",
        run,
      };
    }

    function clearGroup() {
      confirmation.value = {
        title: "清空共享群组",
        detail: "群组中的消息和附件会从所有设备的群组记录中移除。",
        run: () => invoke("nearby_clear"),
      };
    }

    function disconnect() {
      confirmation.value = {
        title: "退出共享群组",
        detail: "此 Mac 将停止接收群组消息。重新加入时需要电脑生成新的邀请。",
        run: store.disconnect,
      };
    }

    async function confirm() {
      const task = confirmation.value;
      if (!task || confirmBusy.value) return;
      confirmBusy.value = true;
      try {
        await task.run();
        confirmation.value = null;
      } catch (error) {
        notify.error(String(error));
      } finally {
        confirmBusy.value = false;
      }
    }

    async function runJoin(retry = false) {
      if (joinBusy.value || disposed || !showJoin.value) return;
      stopCamera();
      joinBusy.value = true;
      joinError.value = "";
      try {
        waiting.value = await store.join(retry ? undefined : invitation.value, deviceName.value);
        if (waiting.value && !disposed && showJoin.value) {
          joinTimer = window.setTimeout(() => void runJoin(true), 1800);
        } else {
          showJoin.value = false;
          invitation.value = "";
          await store.refreshTransfers();
        }
      } catch (error) {
        waiting.value = false;
        joinError.value = String(error);
      } finally {
        joinBusy.value = false;
      }
    }

    async function scanComputers() {
      if (scanning.value) return;
      scanning.value = true;
      scanError.value = "";
      try {
        computers.value = await invoke<NearbyComputer[]>("nearby_discover");
      } catch (error) {
        computers.value = [];
        scanError.value = String(error);
      } finally {
        scanning.value = false;
      }
    }

    watch(showJoin, (open) => {
      if (open) void scanComputers();
    });

    function reconnectComputer() {
      if (joinBusy.value || waiting.value) return;
      closeJoin();
      void store.reconnect(true);
    }

    function closeJoin() {
      if (joinBusy.value) return;
      showJoin.value = false;
      joinError.value = "";
      waiting.value = false;
      window.clearTimeout(joinTimer);
      void report(() => invoke("nearby_cancel_join"));
    }

    function updateConfirmationOpen(open: boolean) {
      if (!open && !confirmBusy.value) confirmation.value = null;
    }

    function updatePreviewOpen(open: boolean) {
      if (!open) closePreview();
    }

    function stopCamera() {
      cameraEpoch += 1;
      window.clearTimeout(cameraTimer);
      cameraStream?.getTracks().forEach((track) => track.stop());
      cameraStream = null;
      if (qrVideo.value) qrVideo.value.srcObject = null;
      cameraActive.value = false;
    }

    async function startCamera() {
      if (cameraActive.value) return;
      const current = ++cameraEpoch;
      cameraActive.value = true;
      joinError.value = "";
      try {
        if (!navigator.mediaDevices?.getUserMedia) throw new Error("当前窗口无法访问摄像头，可以导入二维码图片");
        const { default: decode } = await import("jsqr");
        if (current !== cameraEpoch) return;
        const stream = await navigator.mediaDevices.getUserMedia({ audio: false, video: { facingMode: { ideal: "environment" } } });
        if (current !== cameraEpoch) {
          stream.getTracks().forEach((track) => track.stop());
          return;
        }
        cameraStream = stream;
        await nextTick();
        const video = qrVideo.value;
        const context = document.createElement("canvas").getContext("2d", { willReadFrequently: true });
        if (!video || !context) throw new Error("无法读取摄像头画面");
        video.srcObject = stream;
        await video.play();
        function scan() {
          if (current !== cameraEpoch || !video || !context) return;
          try {
            if (video.videoWidth && video.readyState >= HTMLMediaElement.HAVE_CURRENT_DATA) {
              const code = readInvitationFrame(context, video, video.videoWidth, video.videoHeight, decode);
              if (code) {
                invitation.value = code;
                stopCamera();
                return;
              }
            }
            cameraTimer = window.setTimeout(scan, 180);
          } catch {
            stopCamera();
            joinError.value = "无法读取摄像头画面，可以导入二维码图片";
          }
        }
        scan();
      } catch {
        if (current !== cameraEpoch) return;
        stopCamera();
        joinError.value = "无法使用摄像头，请检查 macOS 摄像头权限，或导入二维码图片";
      }
    }

    watch(showJoin, (open) => {
      if (!open) stopCamera();
    }, { flush: "sync" });

    async function readQr(event: Event) {
      const input = event.target as HTMLInputElement;
      const file = input.files?.[0];
      input.value = "";
      if (!file) return;
      stopCamera();
      try {
        const { default: decode } = await import("jsqr");
        const image = await createImageBitmap(file);
        try {
          if (!showJoin.value || disposed) return;
          const context = document.createElement("canvas").getContext("2d", { willReadFrequently: true });
          if (!context) throw new Error("无法读取二维码图片");
          const code = readInvitationFrame(context, image, image.width, image.height, decode);
          if (!code) throw new Error("图片中未找到电脑端的近传二维码");
          invitation.value = code;
          joinError.value = "";
        } finally {
          image.close();
        }
      } catch (error) {
        joinError.value = String(error);
      }
    }

    async function rename() {
      await report(async () => {
        await invoke("nearby_rename", { name: renameValue.value });
        notify.success("设备名称已更新");
      });
    }

    function changeReceiveFolder(reset = false) {
      void report(async () => {
        const receiveFolder = await invoke<string>(reset ? "nearby_reset_receive_folder" : "nearby_choose_receive_folder");
        store.settings = { ...store.settings, receiveFolder };
      });
    }

    function openLink(url: string) {
      void report(() => invoke("nearby_open_link", { link: url }));
    }

    function globalKey(event: KeyboardEvent) {
      if (store.initializing || store.settingsError || showJoin.value || confirmation.value || preview.value || (!event.metaKey && !event.ctrlKey)) return;
      const key = event.key.toLowerCase();
      if (key === "f") {
        event.preventDefault();
        openHistorySearch();
      }
      if (key === "r" && profile.value) {
        event.preventDefault();
        store.reconnect();
      }
      if (key === "o" && section.value === "chat" && connected.value) {
        event.preventDefault();
        void chooseFiles();
      }
    }

    onMounted(async () => {
      void scrollLatest();
      if (root.value && typeof ResizeObserver !== "undefined") {
        const syncWidth = (width: number) => {
          const narrow = width > 0 && width < 580;
          if (!narrow && isNarrow.value) navDrawerOpen.value = false;
          isNarrow.value = narrow;
        };
        syncWidth(root.value.getBoundingClientRect().width);
        resizeObserver = new ResizeObserver((entries) => {
          for (const entry of entries) syncWidth(entry.contentRect.width);
        });
        resizeObserver.observe(root.value);
      }
      if (!desktop) return;
      window.addEventListener("keydown", globalKey);
      try {
        const stop = await getCurrentWebview().onDragDropEvent(({ payload }) => {
          if (payload.type === "leave") {
            drag.value = false;
            return;
          }
          const target = document.elementFromPoint(payload.position.x / window.devicePixelRatio, payload.position.y / window.devicePixelRatio);
          const inside = Boolean(root.value?.contains(target) && section.value === "chat" && connected.value && !showJoin.value);
          drag.value = inside && payload.type !== "drop";
          if (inside && payload.type === "drop") addPaths(payload.paths);
        });
        if (disposed) stop();
        else unlisten = stop;
      } catch (error) {
        notify.warning(String(error));
      }
    });

    onBeforeUnmount(() => {
      disposed = true;
      if (menuTarget.value) contextMenu.hideAll();
      resizeObserver?.disconnect();
      window.removeEventListener("keydown", globalKey);
      stopCamera();
      window.clearTimeout(joinTimer);
      window.clearTimeout(highlightTimer);
      if (waiting.value || joinBusy.value) void invoke("nearby_cancel_join").catch(() => {});
      unlisten?.();
      closePreview();
    });

    return {
      store,
      desktop,
      MessageSquare,
      receivePreferences,
      transferFilters,
      historyFilters,
      emojis,
      section,
      isNarrow,
      railCollapsed,
      navDrawerOpen,
      drawerOpen,
      root,
      timeline,
      editor,
      qrVideo,
      cameraActive,
      showJoin,
      invitation,
      deviceName,
      joinBusy,
      waiting,
      joinError,
      computers,
      scanning,
      scanError,
      pending,
      text,
      reply,
      sendBusy,
      fileBusy,
      drag,
      emojiOpen,
      unread,
      atBottom,
      highlighted,
      query,
      historyFilter,
      historySender,
      transferFilter,
      confirmation,
      confirmBusy,
      preview,
      previewPath,
      previewableMessages,
      previewIndex,
      stepPreview,
      previewAction,
      replyFromPreview,
      deleteFromPreview,
      menuMessage,
      menuTarget,
      messageMenuId,
      theme,
      chatRows,
      historyPageSize,
      transferActionLabels,
      renameValue,
      connected,
      profile,
      selfMemberName,
      currentSectionTitle,
      endpoint,
      onlineLabel,
      canSubmit,
      activeTransfers,
      latestFiles,
      transferCounts,
      transferRows,
      senderSelectOptions,
      historyRows,
      statusLabels,
      formatDate,
      formatBytes,
      transferProgress,
      transferStatusColor,
      messageSnippet,
      fileToneClass,
      fileTypeIcon,
      memberDeviceIcon,
      memberRoleLabel,
      selectSection,
      toggleRail,
      openJoin,
      openHistorySearch,
      onSenderFilterChange,
      setQrVideo,
      onContextMenuVisibility,
      onContextMenuDelete,
      resizeEditor,
      updateScroll,
      scrollLatest,
      older,
      jump,
      handleDrawerFileClick,
      chooseFiles,
      paste,
      chooseClipboardImage,
      pasteInvitation,
      send,
      startReply,
      insertEmoji,
      composerKey,
      copy,
      fileAction,
      localAction,
      openPreview,
      closePreview,
      openMessageMenu,
      copyFilePath,
      fileActions,
      preserveTimeline,
      messageFileLabel,
      deleteMessage,
      clearGroup,
      disconnect,
      confirm,
      runJoin,
      scanComputers,
      reconnectComputer,
      closeJoin,
      updateConfirmationOpen,
      updatePreviewOpen,
      readQr,
      startCamera,
      stopCamera,
      rename,
      changeReceiveFolder,
      openLink,
      openReceiveFolder: () => report(() => invoke("nearby_open_receive_folder")),
    };
  },
});
