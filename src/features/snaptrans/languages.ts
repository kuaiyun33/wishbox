/** 一个可选语种 */
export interface SnapLanguage {
  /** 传给翻译接口的代码 */
  code: string;
  /** 下拉和工具栏里显示的名字 */
  name: string;
}

/** 自动检测 */
export const autoLang = "auto";

/**
 * 下拉里的语种
 *
 * 注：【未核实】规格 §6.3 S8 只用 OCR 核实到「自动检测语言」「英语」「日语」和一个以「中」开头的截断项，
 * 「中文 (简)」取自 S5 工具栏实测文字。代码风格沿用实测的 zh-CHS / en（规格 §7.2），ja 没有实测依据。
 * 完整列表等 U25 采全、Q11 定下代码后再补。
 */
export const languages: SnapLanguage[] = [
  { code: autoLang, name: "自动检测语言" },
  { code: "en", name: "英语" },
  { code: "ja", name: "日语" },
  { code: "zh-CHS", name: "中文 (简)" },
];

/**
 * 语种代码换成显示名
 *
 * @param code 语种代码
 * @returns 显示名，未登记时退回代码本身
 */
export function languageName(code: string): string {
  return languages.find((item) => item.code === code)?.name ?? code;
}
