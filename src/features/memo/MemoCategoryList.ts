import { defineComponent, onBeforeUnmount, ref, watch, type Ref, type PropType } from "vue";
import { VueDraggable, type SortableEvent } from "vue-draggable-plus";

import type { MemoCategory } from "../../types/memo";

type ItemClassValue = string | Record<string, boolean> | Array<string | Record<string, boolean>>;

export default defineComponent({
  components: { VueDraggable },
  props: {
    modelValue: { type: Array as PropType<readonly MemoCategory[]>, required: true },
    itemKey: { type: Function as PropType<(item: MemoCategory, index: number) => string | number>, required: true },
    handle: String,
    disabled: Boolean,
    animation: { type: Number, default: 180 },
    tag: { type: String, default: "div" },
    listClass: { type: String, default: "" },
    itemClass: { type: [String, Array, Object, Function] as PropType<ItemClassValue | ((item: MemoCategory, index: number) => ItemClassValue)>, default: "" },
    filter: { type: String, default: "button, input, textarea, select, a, [data-no-drag]" },
  },
  emits: {
    "update:modelValue": (items: MemoCategory[]) => Array.isArray(items),
    reorder: (items: MemoCategory[], from: number, to: number) => Array.isArray(items) && from !== to,
  },
  setup(props, { emit }) {
    const internalList = ref<MemoCategory[]>([]) as Ref<MemoCategory[]>;
    const isDragging = ref(false);

    watch(
      () => props.modelValue,
      (val) => {
        internalList.value = [...val];
      },
      { immediate: true },
    );

    function setBodySorting(active: boolean) {
      isDragging.value = active;
      if (typeof document !== "undefined") {
        document.body.classList.toggle("tb-is-sorting", active);
      }
    }

    function onStart() {
      setBodySorting(true);
    }

    function onEnd() {
      setBodySorting(false);
    }

    function onUpdate(evt: SortableEvent) {
      const { oldIndex, newIndex } = evt;
      if (oldIndex == null || newIndex == null || oldIndex === newIndex) return;
      const candidate = [...internalList.value];
      const expectedMoved = props.modelValue[oldIndex];
      const matchesCandidate =
        expectedMoved !== undefined &&
        candidate[newIndex] !== undefined &&
        props.itemKey(candidate[newIndex], newIndex) === props.itemKey(expectedMoved, oldIndex);

      let next: MemoCategory[];
      if (matchesCandidate) {
        next = candidate;
      } else {
        next = [...props.modelValue];
        const [moved] = next.splice(oldIndex, 1);
        if (moved !== undefined) next.splice(newIndex, 0, moved);
      }
      internalList.value = next;
      emit("update:modelValue", next);
      emit("reorder", next, oldIndex, newIndex);
    }

    function resolveItemClass(item: MemoCategory, index: number): ItemClassValue {
      return typeof props.itemClass === "function" ? props.itemClass(item, index) : props.itemClass;
    }

    onBeforeUnmount(() => {
      if (isDragging.value) setBodySorting(false);
    });

    return {
      props,
      internalList,
      isDragging,
      onStart,
      onEnd,
      onUpdate,
      resolveItemClass,
    };
  },
});
