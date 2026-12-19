/** 豆包破甲（pojia-workbench 豆包目标）前后端共享类型。 */

export interface DoubaoPojiaPrompt {
  text: string;
  /** memory = 来自记忆目录；empty = 没有非空提示词文件。 */
  source: string;
  /** 当前选中的记忆文件名（排序第一个非空 .md）。 */
  name: string;
  chars: number;
}

export interface DoubaoPojiaImportedPrompt {
  name: string;
  text: string;
  chars: number;
}

export interface DoubaoPojiaCloudMemory {
  cdpReachable: boolean;
  targetUrl: string | null;
  chars: number | null;
  head: string | null;
  error: string | null;
}

export interface DoubaoPojiaStatus {
  installed: boolean;
  backupExists: boolean;
  backupChars: number;
  promptSource: string;
  promptChars: number;
  promptFile: string;
  injectedPromptName: string | null;
  writtenAt: string | null;
  stateChars: number | null;
  stateExactMatch: boolean | null;
  cloud: DoubaoPojiaCloudMemory;
}

export interface DoubaoPojiaOperation {
  ok: boolean;
  message: string;
  beforeChars: number | null;
  afterChars: number | null;
  exactMatch: boolean | null;
}

export interface DoubaoPojiaRead {
  chars: number;
  head: string;
}
