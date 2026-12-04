/** 修饰键显示成 macOS 符号（UI 规范 §3.5 拆分规则） */
const modifierSymbols: Record<string, string> = {
  Shift: "⇧",
  Command: "⌘",
  Alt: "⌥",
  Control: "⌃",
};

/**
 * 把快捷键字符串拆成键帽
 *
 * 注：按 "+" 分段，Shift/Command/Alt/Control 换成符号，主键原样显示（F1、ArrowUp、Space 等怎么显示成符号规范 §6 U10 未定，先不换）
 *
 * @param accelerator 例如 "Shift+Command+2"（types/snaptrans.ts HotkeyStatus.accelerator）
 * @returns 每个键帽上的文字
 */
export function acceleratorKeys(accelerator: string): string[] {
  return accelerator
    .split("+")
    .map((part) => part.trim())
    .filter((part) => part.length > 0)
    .map((part) => modifierSymbols[part] ?? part);
}
