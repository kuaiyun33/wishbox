import { Message } from "vueui";

/** 将业务消息发送到当前窗口的 VueUI 提示层。 */
export const notify = {
  info: (message: string) => Message.info({ message }),
  success: (message: string) => Message.success({ message }),
  warning: (message: string) => Message.warning({ message }),
  error: (message: string) => Message.error({ message }),
};
