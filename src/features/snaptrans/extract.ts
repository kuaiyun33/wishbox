import type { GetTextType, TranslateBlock } from "../../types/snaptrans";

/** 提取菜单里的一项 */
export interface ExtractOption {
  type: GetTextType;
  label: string;
  icon: string;
  disabledIcon: string;
}

/** 提取菜单四项，顺序按规格 §6.3 S9 */
export const extractOptions: ExtractOption[] = [
  {
    type: "origin",
    label: "原文",
    icon: "/snaptrans/png/ic_getText_origin__rep0.png",
    disabledIcon: "/snaptrans/png/ic_getText_origin_disable__rep0.png",
  },
  {
    type: "trans",
    label: "译文",
    icon: "/snaptrans/png/ic_getText_trans__rep0.png",
    disabledIcon: "/snaptrans/png/ic_getText_trans_disable__rep0.png",
  },
  {
    type: "originAndTrans",
    label: "原文＋译文",
    icon: "/snaptrans/png/ic_getText_originAndTrans__rep0.png",
    disabledIcon: "/snaptrans/png/ic_getText_originAndTrans_disable__rep0.png",
  },
  {
    type: "contrast",
    label: "逐句对照",
    icon: "/snaptrans/png/ic_getText_contrast__rep0.png",
    disabledIcon: "/snaptrans/png/ic_getText_contrast_disable__rep0.png",
  },
];

function sources(blocks: TranslateBlock[]): string[] {
  return blocks.map((block) => block.sourceText);
}

/** 跳过 skipTranslate 块的译文（规格 §8.2） */
function translations(blocks: TranslateBlock[]): string[] {
  return blocks.filter((block) => !block.skipTranslate).map((block) => block.translatedText);
}

/**
 * 按提取格式拼文字
 *
 * 注：四种拼法都是规格 §8.2 的【提案】，官方实际拼法见 U27
 *
 * @param type 提取格式
 * @param blocks 翻译结果里的文字块
 * @param keepLineBreaks 是否保留同一文本块之间的换行
 * @returns 写进剪贴板的文字
 */
export function buildExtractText(type: GetTextType, blocks: TranslateBlock[], keepLineBreaks = true): string {
  const separator = keepLineBreaks ? "\n" : " ";
  switch (type) {
    case "origin":
      return sources(blocks).join(separator);
    case "trans":
      return translations(blocks).join(separator);
    case "originAndTrans":
      return `${sources(blocks).join(separator)}\n\n${translations(blocks).join(separator)}`;
    case "contrast":
      return blocks
        .map((block) => (block.skipTranslate ? block.sourceText : `${block.sourceText}\n${block.translatedText}`))
        .join("\n\n");
  }
}

/**
 * 钉图「复制」用的文字
 *
 * 注：规格 §8.2 的【提案】，分隔符见 U27
 *
 * @param blocks 翻译结果里的文字块
 * @param keepLineBreaks 是否保留同一文本块之间的换行
 * @returns 写进剪贴板的文字
 */
export function buildPinCopyText(blocks: TranslateBlock[], keepLineBreaks = true): string {
  const separator = keepLineBreaks ? "\n" : " ";
  return `原文：${sources(blocks).join(separator)}\n译文：${translations(blocks).join(separator)}`;
}
