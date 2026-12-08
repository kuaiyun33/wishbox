import {
  Fragment, computed, defineComponent, h, onBeforeUnmount, onMounted, ref, useId,
  type ComponentPublicInstance, type PropType, type Slots, type VNode,
} from "vue";
import {
  Message as VueMessage,
  VuiAlert, VuiButton, VuiCheckboxGroup, VuiContextMenu, VuiDrawer, VuiDrawerBody,
  VuiDrawerFooter, VuiDrawerHeader, VuiDropdownMenu, VuiPagination, VuiProgressSegments,
  useContextMenu, VuiSkeletonParagraph, VuiTable,
  type AlertType, type DropdownMenuItem, type TableColumn as Column,
  type TableRecord,
} from "vueui";

/** Live feedback uses the VueUI host even when requested from a service. */
type Feedback = string | { content: string; duration: number };
function messageOptions(value: Feedback) {
  return typeof value === "string" ? { message: value } : { message: value.content, duration: value.duration };
}
export const Message = {
  info: (value: Feedback) => VueMessage.info(messageOptions(value)),
  success: (value: Feedback) => VueMessage.success(messageOptions(value)),
  warning: (value: Feedback) => VueMessage.warning(messageOptions(value)),
  error: (value: Feedback) => VueMessage.error(messageOptions(value)),
};

/** Account notices share the theme's semantic fills and icons. */
export const Alert = defineComponent({
  name: "AccountNotice",
  props: {
    type: { type: String as PropType<AlertType | "error">, default: "info" },
    closable: Boolean,
  },
  setup(props, { attrs, slots }) {
    return () => h(VuiAlert, {
      ...attrs, type: props.type === "error" ? "danger" : props.type,
      showIcon: true, closable: props.closable, flex: true,
    }, { description: slots.default });
  },
});

/** Drawers keep their forms scrollable and actions fixed, with a shared close policy. */
export const Drawer = defineComponent({
  name: "AccountDrawer",
  props: {
    visible: Boolean,
    title: String,
    width: [String, Number],
    footer: { type: Boolean, default: true },
    closable: { type: Boolean, default: true },
    escToClose: { type: Boolean, default: true },
    maskClosable: { type: Boolean, default: true },
    unmountOnClose: Boolean,
    okLoading: Boolean,
    okText: { type: String, default: "确定" },
    cancelText: { type: String, default: "取消" },
  },
  emits: { "update:visible": (_open: boolean) => true, cancel: () => true, ok: () => true },
  setup(props, { emit, slots }) {
    function close(): void {
      emit("update:visible", false);
      emit("cancel");
    }
    return () => h(VuiDrawer, {
      open: props.visible,
      width: props.width,
      footerAlign: "left",
      maskClosable: props.maskClosable && props.escToClose,
      "aria-label": props.title,
      onClose: close,
      onKeydown: (event: KeyboardEvent) => {
        if (props.escToClose && !props.maskClosable && event.key === "Escape"
            && !event.defaultPrevented && !event.isComposing) {
          event.stopPropagation();
          close();
        }
      },
    }, {
      default: () => [
        props.closable
          ? h(VuiDrawerHeader, { title: props.title, onClose: close })
          : h("div", { class: "vui-drawer-header" }, props.title),
        h(VuiDrawerBody, null, slots.default),
        props.footer || slots.footer
          ? h(VuiDrawerFooter, { class: "account-drawer-footer" }, slots.footer ?? (() => [
              h(VuiButton, { type: "primary", loading: props.okLoading, onClick: () => emit("ok") }, () => props.okText),
              h(VuiButton, { onClick: close }, () => props.cancelText),
            ]))
          : null,
      ],
    });
  },
});

function flatten(nodes: VNode[] | undefined): VNode[] {
  return (nodes ?? []).flatMap(node =>
    node.type === Fragment && Array.isArray(node.children)
      ? flatten(node.children as VNode[])
      : [node]);
}

function nodeSlots(node: VNode): Slots | undefined {
  return node.children && !Array.isArray(node.children) && typeof node.children === "object"
    ? node.children as Slots
    : undefined;
}

/** 声明账号菜单项，文字和前置图标交由 VueUI 渲染。 */
export const Doption = defineComponent({
  name: "AccountMenuOption",
  props: {
    value: { type: String, required: true },
    label: { type: String, required: true },
    icon: String,
  },
  setup: () => () => null,
});

/** Menu content is rendered by VueUI, including account context-click variants. */
export const Dropdown = defineComponent({
  name: "AccountMenu",
  props: { trigger: String },
  emits: { select: (_value: string) => true },
  setup(props, { slots, emit }) {
    const id = useId();
    const contextMenu = useContextMenu({ id });
    return () => {
      const menus: DropdownMenuItem[] = flatten(slots.content?.())
        .filter(node => node.type === Doption && typeof node.props?.value === "string")
        .map(node => ({ value: node.props?.value, label: node.props?.label, icon: node.props?.icon }));
      if (props.trigger === "contextMenu") {
        return h("span", {
          onContextmenu: (event: MouseEvent) => contextMenu.show({ event }),
          onKeydown: (event: KeyboardEvent) => {
            if (event.key !== "ContextMenu" && !(event.shiftKey && event.key === "F10")) return;
            const box = (event.currentTarget as HTMLElement).getBoundingClientRect();
            contextMenu.show({ event, position: { x: box.left, y: box.bottom } });
          },
        }, [
          slots.default?.(),
          h(VuiContextMenu, {
            id,
            menus: menus.map(({ value, label, icon }) => ({ key: value, label, icon })),
            onMenuClick: value => emit("select", value),
          }),
        ]);
      }
      return h(VuiDropdownMenu, { menus, onSelect: value => emit("select", value) }, {
        label: slots.default,
      });
    };
  },
});

export const TableColumn = defineComponent({
  name: "AccountTableColumn",
  props: {
    title: String,
    dataIndex: String,
    width: Number,
    fixed: String as PropType<"left" | "right">,
    align: String as PropType<"left" | "center" | "right">,
    ellipsis: Boolean,
  },
  setup: () => () => null,
});

/** 列插槽保留各账号/审计表格格式化逻辑，并交由 VueUI 渲染；可选 rowKey 支持稳定行键且默认回退索引。 */
export const Table = defineComponent({
  name: "AccountTable",
  props: {
    data: { type: Array as PropType<TableRecord[]>, default: () => [] },
    rowKey: [String, Function] as PropType<string | ((record: TableRecord, index: number) => string)>,
    bordered: Boolean,
    pagination: [Boolean, Object],
    tableLayout: String as PropType<"auto" | "fixed">,
  },
  setup(props, { slots }) {
    function resolveRowKey(record: TableRecord, index: number): string {
      if (typeof props.rowKey === "function") {
        return String(props.rowKey(record, index));
      }
      if (typeof props.rowKey === "string" && props.rowKey.length > 0) {
        const value = record[props.rowKey];
        if (value !== undefined && value !== null) {
          return String(value);
        }
      }
      return String(index);
    }

    return () => {
      const columns = flatten(slots.columns?.() ?? slots.default?.())
        .filter(node => node.type === TableColumn)
        .map((node, index): Column => {
          const cell = nodeSlots(node)?.cell;
          const key = node.props?.dataIndex ?? node.props?.["data-index"] ?? `column-${index}`;
          return {
            title: node.props?.title ?? "",
            key,
            width: node.props?.width,
            fixed: node.props?.fixed,
            align: node.props?.align,
            ellipsis: node.props?.ellipsis === "" ? true : node.props?.ellipsis,
            cellRender: cell ? (_value, record, rowIndex) => cell({ record, rowIndex }) : undefined,
          };
        });
      const rows = props.data.map((record, index) => ({
        ...record,
        _accountTableRow: resolveRowKey(record, index),
      }));
      return h(VuiTable, {
        columns, dataSource: rows, rowKey: "_accountTableRow",
        bordered: props.bordered,
        tableLayout: props.tableLayout,
        pagination: (props.pagination && typeof props.pagination === "object"
          ? props.pagination
          : undefined) as InstanceType<typeof VuiTable>["$props"]["pagination"],
      });
    };
  },
});

export const CheckboxGroup = defineComponent({
  name: "AccountCheckboxGroup",
  props: { value: { type: Array as PropType<string[]>, required: true } },
  emits: { "update:value": (_next: string[]) => true },
  setup(props, { slots, emit }) {
    return () => h(VuiCheckboxGroup, {
      value: props.value,
      options: flatten(slots.default?.()).flatMap(node => {
        const value = node.props?.value;
        if (typeof value !== "string") return [];
        const label = nodeSlots(node)?.default?.()
          .map(item => typeof item.children === "string" ? item.children : "").join("");
        return [{ value, label: label || value }];
      }),
      "onUpdate:value": next => emit("update:value", next),
    });
  },
});

export const Pagination = defineComponent({
  name: "AccountPagination",
  props: { current: Number, total: Number, pageSize: Number, size: { type: String as PropType<"small" | "normal">, default: "small" } },
  emits: { "update:current": (_page: number) => true, change: (_page: number) => true },
  setup(props, { emit }) {
    return () => h(VuiPagination, {
      ...props, align: "right", onPaging: (page: number) => {
        emit("update:current", page);
        emit("change", page);
      },
    });
  },
});

const DEFAULT_PROGRESS_SEGMENTS = 20;
const DEFAULT_PROGRESS_SEGMENT_WIDTH = 4;
const DEFAULT_PROGRESS_GAP = 2;

function parseLengthPx(value: string | number | undefined, fallback: number): number {
  if (typeof value === "number" && Number.isFinite(value) && value > 0) return value;
  if (typeof value === "string") {
    const parsed = Number.parseFloat(value);
    if (Number.isFinite(parsed) && parsed > 0) return parsed;
  }
  return fallback;
}

/** 通用进度/占用条统一采用 VueUI 分段占用条，并按容器宽度自适应格数以保持统一竖格比例。 */
export const Progress = defineComponent({
  name: "AccountQuotaProgress",
  props: {
    percent: Number,
    color: String,
    size: { type: String as PropType<"small" | "normal">, default: "small" },
    showText: Boolean,
    segments: Number,
    width: [String, Number] as PropType<string | number>,
    segmentWidth: [String, Number] as PropType<string | number>,
    height: [String, Number] as PropType<string | number>,
    gap: [String, Number] as PropType<string | number>,
    trackColor: String,
    gradientStart: String,
    gradientEnd: String,
  },
  setup(props) {
    const measuredWidth = ref(0);
    let observedEl: HTMLElement | null = null;
    let observer: ResizeObserver | null = null;

    function stopObserve(): void {
      observer?.disconnect();
      observer = null;
      observedEl = null;
    }

    function observe(el: HTMLElement | null): void {
      if (el === observedEl) return;
      stopObserve();
      observedEl = el;
      if (!el) return;
      const update = (nextWidth: number): void => {
        if (Number.isFinite(nextWidth) && nextWidth > 0) {
          measuredWidth.value = nextWidth;
        }
      };
      update(el.getBoundingClientRect().width);
      if (typeof ResizeObserver !== "undefined") {
        observer = new ResizeObserver((entries) => {
          for (const entry of entries) {
            update(entry.contentRect.width);
          }
        });
        observer.observe(el);
      }
    }

    function bindRoot(target: Element | ComponentPublicInstance | null): void {
      const dom = target && "$el" in target ? target.$el : target;
      observe(dom instanceof HTMLElement ? dom : null);
    }

    onMounted(() => {
      if (observedEl) {
        const nextWidth = observedEl.getBoundingClientRect().width;
        if (Number.isFinite(nextWidth) && nextWidth > 0) measuredWidth.value = nextWidth;
      }
    });
    onBeforeUnmount(stopObserve);

    const value = computed(() => {
      const raw = (props.percent ?? 0) * 100;
      if (!Number.isFinite(raw)) return 0;
      return Math.min(100, Math.max(0, Math.round(raw * 1e6) / 1e6));
    });

    const resolvedSegments = computed(() => {
      if (props.segments != null && Number.isFinite(props.segments)) {
        return Math.max(1, Math.min(200, Math.floor(props.segments)));
      }
      if (measuredWidth.value <= 0) return DEFAULT_PROGRESS_SEGMENTS;
      const slot = parseLengthPx(props.segmentWidth, DEFAULT_PROGRESS_SEGMENT_WIDTH);
      const gap = parseLengthPx(props.gap, DEFAULT_PROGRESS_GAP);
      return Math.max(1, Math.min(200, Math.round((measuredWidth.value + gap) / (slot + gap))));
    });

    const resolvedHeight = computed(() => props.height ?? (props.size === "normal" ? 10 : 8));

    return () => h(VuiProgressSegments, {
      ref: bindRoot,
      class: "account-quota-progress-frame",
      width: props.width ?? "100%",
      value: value.value,
      segments: resolvedSegments.value,
      segmentWidth: props.segmentWidth ?? DEFAULT_PROGRESS_SEGMENT_WIDTH,
      height: resolvedHeight.value,
      gap: props.gap ?? DEFAULT_PROGRESS_GAP,
      progressColor: props.color,
      trackColor: props.trackColor,
      gradientStart: props.gradientStart,
      gradientEnd: props.gradientEnd,
    });
  },
});

export const Skeleton = defineComponent({
  name: "AccountSkeleton",
  props: { animation: Boolean },
  setup(props, { slots }) {
    return () => h("div", { role: "status", "aria-label": "加载中", "aria-busy": true,
      class: { "account-skeleton--active": props.animation },
    }, slots.default?.());
  },
});

export const SkeletonLine = defineComponent({
  name: "AccountSkeletonLines",
  props: { rows: { type: Number, default: 4 } },
  setup(props) {
    return () => h(VuiSkeletonParagraph, { rows: props.rows, active: true });
  },
});
