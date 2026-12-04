<script setup lang="ts">
import { VuiTag as Tag, VuiTooltip as Tooltip } from "vueui";
import { Alert, Drawer, Message, Progress, Skeleton, SkeletonLine } from "../shared/account-controls";
import {
  ArrowUpRight,
  Copy,
  FolderOpen,
  GitBranch,
} from "@lucide/vue";
import { computed } from "vue";
import { useAntigravityStore } from "../../stores/antigravity";
import {
  conversationKindLabel,
  dataSourceLabel,
  formatCompactTokens,
  formatFullNumber,
  formatIsoShort,
  formatIsoTime,
  formatPercent,
  formatUsd,
} from "./format";

const store = useAntigravityStore();

const conv = computed(() => store.detail?.conversation ?? null);
const audit = computed(() => conv.value?.audit ?? null);

const cacheTotal = computed(() => {
  const exact = conv.value?.exact;
  return exact ? exact.cacheReadTokens + exact.cacheWriteTokens : 0;
});

function segPct(val: number): number {
  const total = conv.value?.exact.totalTokens ?? 0;
  return total > 0 ? (val / total) * 100 : 0;
}

const peakColor = computed(() => {
  const pct = audit.value?.peakContextPercent ?? 0;
  if (pct >= 85) return "var(--app-danger)";
  if (pct >= 65) return "var(--app-warning)";
  return "var(--app-success)";
});

async function copyId(id: string): Promise<void> {
  try {
    await navigator.clipboard.writeText(id);
    Message.success("已复制会话 ID");
  } catch {
    Message.error("复制失败");
  }
}

function jumpToConversation(conversationId: string): void {
  void store.openConversationDetail(conversationId);
}
</script>

<template>
  <Drawer
    :visible="store.detailOpen"
    :title="conv ? conv.displayTitle : '会话 Token 审计'"
    :width="'min(740px, 95vw)'"
    :footer="false"
    unmount-on-close
    @cancel="store.closeConversationDetail()"
  >
    <div class="agu-detail">
      <Skeleton v-if="store.detailLoading" animation>
        <SkeletonLine :rows="8" />
      </Skeleton>

      <Alert v-else-if="store.detailError" type="error">
        {{ store.detailError }}
      </Alert>

      <template v-else-if="conv && audit">
        <!-- 头部身份信息 -->
        <section class="agu-detail-card">
          <div class="agu-detail-tags">
            <Tag size="small" :color="conv.kind === 'main' ? 'blue' : conv.kind === 'swarm' ? 'purple' : 'orange'">
              {{ conversationKindLabel(conv.kind) }}
            </Tag>
            <Tag size="small">
              {{ conv.clientSource === "cli" ? "CLI" : "Desktop" }} · {{ dataSourceLabel(conv.dataSource) }}
            </Tag>
            <Tag v-if="conv.agentName" size="small">{{ conv.agentName }}</Tag>
            <span class="agu-detail-time">最近活跃 {{ formatIsoShort(conv.lastModifiedTime) }}</span>
          </div>

          <div class="agu-detail-path-row">
            <span v-if="conv.workspacePath" class="agu-detail-path" :title="conv.workspacePath">
              <FolderOpen :size="13" />
              {{ conv.workspacePath }}
            </span>
            <button
              type="button"
              class="agu-copy-btn"
              title="复制完整会话 ID"
              @click="copyId(conv.conversationId)"
            >
              <code>{{ conv.conversationId.slice(0, 12) }}…</code>
              <Copy :size="12" />
            </button>
          </div>

          <div v-if="conv.parentConversationId" class="agu-lineage">
            <GitBranch :size="13" />
            <span>父会话：</span>
            <button type="button" @click="jumpToConversation(conv.parentConversationId)">
              {{ conv.parentTitle || conv.parentConversationId }}
              <ArrowUpRight :size="12" />
            </button>
          </div>

          <div v-if="conv.children.length > 0" class="agu-children">
            <span class="agu-children__label">派生子会话（{{ conv.children.length }}）</span>
            <div class="agu-children__list">
              <button
                v-for="child in conv.children"
                :key="child.conversationId"
                type="button"
                class="agu-child-pill"
                @click="jumpToConversation(child.conversationId)"
              >
                <span>{{ child.agentName || conversationKindLabel(child.kind) }}</span>
                <em>{{ child.title }}</em>
                <strong>{{ formatCompactTokens(child.exactTotalTokens) }}</strong>
              </button>
            </div>
          </div>
        </section>

        <!-- 总量 + 构成条 -->
        <section class="agu-detail-card">
          <div class="agu-detail-summary-top">
            <div>
              <span class="agu-k-label">精确 Token 总计</span>
              <strong class="agu-detail-big" :title="formatFullNumber(conv.exact.totalTokens)">
                {{ formatCompactTokens(conv.exact.totalTokens) }}
              </strong>
            </div>
            <div class="agu-detail-cost">
              <span class="agu-k-label">API 参考费</span>
              <strong>{{ formatUsd(conv.estimatedCostUsd) }}</strong>
              <em v-if="conv.cacheSavingsUsd > 0">省 {{ formatUsd(conv.cacheSavingsUsd) }}</em>
            </div>
          </div>

          <div class="agu-comp-bar">
            <div class="is-input" :style="{ width: `${segPct(conv.exact.inputTokens)}%` }" />
            <div class="is-thinking" :style="{ width: `${segPct(conv.exact.thinkingTokens)}%` }" />
            <div class="is-output" :style="{ width: `${segPct(conv.exact.outputTokens)}%` }" />
            <div class="is-cache" :style="{ width: `${segPct(cacheTotal)}%` }" />
          </div>

          <div class="agu-detail-breakdown">
            <div>
              <span><i class="ag-dot is-input" />Input</span>
              <strong>{{ formatCompactTokens(conv.exact.inputTokens) }}</strong>
            </div>
            <div>
              <span><i class="ag-dot is-thinking" />Thinking</span>
              <strong>{{ formatCompactTokens(conv.exact.thinkingTokens) }}</strong>
            </div>
            <div>
              <span><i class="ag-dot is-output" />Output</span>
              <strong>{{ formatCompactTokens(conv.exact.outputTokens) }}</strong>
            </div>
            <div>
              <span><i class="ag-dot is-cache" />Cache</span>
              <strong :title="`读 ${formatFullNumber(conv.exact.cacheReadTokens)} / 写 ${formatFullNumber(conv.exact.cacheWriteTokens)}`">
                {{ formatCompactTokens(cacheTotal) }}
              </strong>
            </div>
          </div>
        </section>

        <!-- 上下文执行审计 -->
        <section class="agu-detail-card">
          <div class="agu-detail-head-row">
            <h4>上下文与执行审计</h4>
            <Tag v-if="audit.compactionCount > 0" size="small" color="orange">
              压缩 {{ audit.compactionCount }} 次（步数 {{ audit.compactionSteps.join(", ") }}）
            </Tag>
          </div>

          <div v-if="audit.contextLimitTokens > 0" class="agu-ctx-row">
            <div class="agu-ctx-row__top">
              <span>
                峰值上下文 <strong>{{ formatCompactTokens(audit.peakContextTokens) }}</strong> /
                {{ formatCompactTokens(audit.contextLimitTokens) }}（最新 {{ formatCompactTokens(audit.latestContextTokens) }}）
              </span>
              <strong>{{ formatPercent(audit.peakContextPercent, 1) }}</strong>
            </div>
            <Progress
              size="small"
              :percent="Math.min(100, Math.max(0, audit.peakContextPercent)) / 100"
              :show-text="false"
              :color="peakColor"
            />
          </div>

          <div class="agu-audit-metrics">
            <span>提问 <strong>{{ audit.userPromptCount }}</strong></span>
            <span>回复 <strong>{{ audit.assistantTurnCount }}</strong></span>
            <span>工具 <strong>{{ audit.toolCallCount }}</strong></span>
            <span>命令 <strong>{{ audit.commandExecutionCount }}</strong></span>
            <span>读文件 <strong>{{ audit.fileReadCount }}</strong></span>
            <span>改文件 <strong>{{ audit.fileEditCount }}</strong></span>
            <span v-if="audit.subagentSpawnCount > 0">
              子代理 <strong>{{ audit.subagentSpawnCount }}</strong>
            </span>
          </div>

          <div v-if="audit.topTools.length > 0" class="agu-chip-line">
            <span class="agu-chip-line__label">高频工具</span>
            <span v-for="t in audit.topTools.slice(0, 8)" :key="t.toolName" class="agu-chip-tag">
              <code>{{ t.toolName }}</code> ×{{ t.count }}
            </span>
          </div>

          <div v-if="audit.activeFiles.length > 0" class="agu-chip-line">
            <span class="agu-chip-line__label">涉及文件</span>
            <Tooltip v-for="f in audit.activeFiles.slice(0, 10)" :key="f" :content="f">
              <span class="agu-chip-tag">{{ f.split("/").pop() || f }}</span>
            </Tooltip>
          </div>
        </section>

        <!-- 按模型拆分 -->
        <section v-if="conv.modelBreakdown.length > 0" class="agu-detail-card">
          <div class="agu-detail-head-row">
            <h4>模型拆分（{{ conv.modelBreakdown.length }}）</h4>
          </div>
          <div class="agu-table-scroll">
            <table class="agu-table">
              <thead>
                <tr>
                  <th>模型</th>
                  <th class="is-num">轮次</th>
                  <th class="is-num">总计</th>
                  <th class="is-num">Thinking</th>
                  <th class="is-num">Output</th>
                  <th class="is-num">参考费</th>
                </tr>
              </thead>
              <tbody>
                <tr v-for="m in conv.modelBreakdown" :key="m.modelId">
                  <td>{{ m.modelDisplayName }}</td>
                  <td class="is-num">{{ m.turnCount }}</td>
                  <td class="is-num is-strong">{{ formatCompactTokens(m.exact.totalTokens) }}</td>
                  <td class="is-num is-thinking">{{ formatCompactTokens(m.exact.thinkingTokens) }}</td>
                  <td class="is-num is-output">{{ formatCompactTokens(m.exact.outputTokens) }}</td>
                  <td class="is-num">{{ formatUsd(m.estimatedCostUsd) }}</td>
                </tr>
              </tbody>
            </table>
          </div>
        </section>

        <!-- 逐轮明细 -->
        <section class="agu-detail-card">
          <div class="agu-detail-head-row">
            <h4>逐轮响应明细（{{ conv.turns.length }}）</h4>
          </div>
          <div v-if="conv.turns.length > 0" class="agu-table-scroll is-tall">
            <table class="agu-table">
              <thead>
                <tr>
                  <th>步数</th>
                  <th>时间</th>
                  <th>模型</th>
                  <th class="is-num">Input</th>
                  <th class="is-num">Thinking</th>
                  <th class="is-num">Output</th>
                  <th class="is-num">Cache</th>
                  <th class="is-num">参考费</th>
                </tr>
              </thead>
              <tbody>
                <tr v-for="turn in conv.turns" :key="`${turn.stepIndex}-${turn.messageId ?? ''}`">
                  <td class="is-num">#{{ turn.stepIndex }}</td>
                  <td class="is-muted">{{ formatIsoTime(turn.timestamp) }}</td>
                  <td class="agu-ellipsis-cell" :title="turn.modelDisplayName">
                    {{ turn.modelDisplayName }}
                    <span v-if="!turn.isExact" class="agu-est-tag">估</span>
                  </td>
                  <td class="is-num">
                    {{ formatCompactTokens(turn.isExact ? turn.exact.inputTokens : turn.estimated.inputTokens) }}
                  </td>
                  <td class="is-num is-thinking">
                    {{ turn.isExact ? formatCompactTokens(turn.exact.thinkingTokens) : "—" }}
                  </td>
                  <td class="is-num is-output">
                    {{ formatCompactTokens(turn.isExact ? turn.exact.outputTokens : turn.estimated.outputTokens) }}
                  </td>
                  <td class="is-num">
                    {{
                      turn.isExact
                        ? formatCompactTokens(turn.exact.cacheReadTokens + turn.exact.cacheWriteTokens)
                        : "—"
                    }}
                  </td>
                  <td class="is-num">{{ formatUsd(turn.estimatedCostUsd) }}</td>
                </tr>
              </tbody>
            </table>
          </div>
          <div v-else class="agu-empty-box">该会话暂无逐轮步骤明细</div>
        </section>
      </template>
    </div>
  </Drawer>
</template>
