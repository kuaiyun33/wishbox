import { nextTick, readonly, ref, shallowRef } from "vue";

/** 业务确认文案和确认按钮的语义 */
interface Confirmation {
  title: string;
  content: string;
  okText: string;
  danger?: boolean;
  acknowledgment?: string;
}

interface DialogRequest extends Confirmation {
  resolve?: (accepted: boolean) => void;
}

const waiting: DialogRequest[] = [];
const current = shallowRef<DialogRequest>();
const open = ref(false);
let closing = false;

function presentNext(): void {
  if (open.value || closing) return;
  current.value = waiting.shift();
  open.value = current.value !== undefined;
}

/**
 * 请求业务确认；取消、关闭、按 Esc 或点击遮罩均不执行操作
 *
 * @param options 提示内容与确认操作
 * @returns 是否明确确认
 */
export function confirmAction(options: Confirmation): Promise<boolean> {
  return new Promise((resolve) => {
    waiting.push({ ...options, resolve });
    presentNext();
  });
}

/**
 * 将通知排入同一弹窗队列，不覆盖正在等待用户确认的操作
 *
 * @param title 通知标题
 * @param content 纯文本正文
 * @returns void
 */
export function showNotice(title: string, content: string): void {
  waiting.push({ title, content, okText: "知道了" });
  presentNext();
}

function finish(accepted: boolean): void {
  if (!open.value) return;
  closing = true;
  open.value = false;
  current.value?.resolve?.(accepted);
  // 注：先让 VueUI 释放当前弹窗的焦点，再打开下一项
  void nextTick(() => {
    closing = false;
    presentNext();
  });
}

/**
 * 读取弹窗宿主状态
 *
 * @returns 只读请求、可见状态与统一关闭入口
 */
export function useDialogHost() {
  return { current: readonly(current), open: readonly(open), finish };
}
