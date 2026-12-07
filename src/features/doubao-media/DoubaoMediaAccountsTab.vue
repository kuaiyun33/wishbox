<script setup lang="ts">
import {
  VuiButton as Button,
  VuiForm as Form,
  VuiFormItem as FormItem,
  VuiInput as Input,
  VuiInputNumber as InputNumber,
  VuiModalBody as ModalBody,
  VuiModalDialog as ModalDialog,
  VuiModalFooter as ModalFooter,
  VuiModalHeader as ModalHeader,
  VuiStatus as Status,
  VuiSwitch as Switch,
  VuiTag as Tag,
  VuiTooltip as Tooltip,
  VuiTypographyParagraph as TypographyParagraph,
  type TypographyEllipsis,
} from "vueui";
import { Doption, Dropdown, Message, Table, TableColumn } from "../shared/account-controls";
import { Info, Play, Plus, RotateCcw, Users } from "@lucide/vue";
import { computed, reactive, ref } from "vue";
import { confirmAction } from "../../components/app-dialog-state";
import { useDoubaoMediaStore } from "../../stores/doubaoMedia";
import type { DoubaoAccountEntry, DoubaoAccountStrategy } from "../../types/doubaoMedia";
import { doubaoAccountBadge, extractErrorMessage, formatShortTime } from "./format";

const store = useDoubaoMediaStore();
const busy = ref(false);
const activeRowId = ref<string | null>(null);
const ERROR_ELLIPSIS: TypographyEllipsis = { rows: 2, expandable: true };

const addModalOpen = ref(false);
const addDraft = reactive({
  label: "",
  customPort: false,
  cdpPort: 9227,
  autoLogin: true,
});

const editModalOpen = ref(false);
const editDraft = reactive({
  id: "",
  label: "",
  cdpPort: 9226,
});

const pool = computed(() => store.state?.accountPool ?? null);
const accounts = computed(() => pool.value?.accounts ?? []);
const isEmbedded = computed(() => store.state?.env.browserIsEmbedded !== false);

const strategies: ReadonlyArray<{ value: DoubaoAccountStrategy; shortLabel: string; label: string }> = [
  { value: "round-robin", shortLabel: "轮询", label: "顺序轮询（推荐）" },
  { value: "least-used", shortLabel: "最少", label: "最少调用均衡" },
  { value: "random", shortLabel: "随机", label: "随机调度" },
];

const ruleTooltip =
  "新对话按所选策略在已启用且健康的账号间自动轮询（不同账号独立队列可并发）；每条会话都会强绑定创建它的账号，续接对话自动路由回原账号不串号。若某账号弹出人机验证，会自动暂停向其派发新任务并提示手动切到前台完成验证（绝不绕过验证）。";

const poolDotTone = computed<"success" | "warning" | "error" | "muted">(() => {
  const s = pool.value?.summary;
  if (!s || s.total === 0) return "muted";
  if (s.healthy > 0 && s.needsVerify === 0 && s.coolingDown === 0) return "success";
  if (s.healthy > 0) return "warning";
  return s.online > 0 || s.needsVerify > 0 ? "error" : "muted";
});

function suggestNextPort(): number {
  const maxPort = accounts.value.reduce((m, a) => Math.max(m, a.cdpPort), store.state?.config.cdpPort ?? 9226);
  return Math.min(65535, maxPort + 1);
}

function openAddModal(): void {
  addDraft.label = `豆包账号 #${accounts.value.length + 1}`;
  addDraft.customPort = false;
  addDraft.cdpPort = suggestNextPort();
  addDraft.autoLogin = true;
  addModalOpen.value = true;
}

async function runPoolAction(fn: () => Promise<unknown>, okText?: string, rowId?: string): Promise<void> {
  if (busy.value) return;
  busy.value = true;
  activeRowId.value = rowId ?? "__all__";
  try {
    await fn();
    if (okText) Message.success(okText);
  } catch (cause) {
    Message.error(extractErrorMessage(cause));
  } finally {
    busy.value = false;
    activeRowId.value = null;
  }
}

async function handleStrategy(next: DoubaoAccountStrategy): Promise<void> {
  if (busy.value || pool.value?.strategy === next) return;
  const label = strategies.find((s) => s.value === next)?.label ?? next;
  await runPoolAction(
    () => store.setDoubaoAccountStrategy(next),
    `豆包多账号调度策略已切换为「${label}」（热生效）`,
  );
}

async function handleAddAccount(): Promise<void> {
  const label = addDraft.label.trim() || `豆包账号 #${accounts.value.length + 1}`;
  const cdpPort = addDraft.customPort ? Number(addDraft.cdpPort) : null;
  await runPoolAction(async () => {
    await store.addDoubaoAccount({ label, cdpPort, autoLogin: addDraft.autoLogin });
    addModalOpen.value = false;
  }, addDraft.autoLogin ? `已新增「${label}」并弹出独立登录窗口，扫码后自动切回后台` : `已新增独立账号「${label}」`);
}

function openEditModal(row: DoubaoAccountEntry): void {
  editDraft.id = row.id;
  editDraft.label = row.label;
  editDraft.cdpPort = row.cdpPort;
  editModalOpen.value = true;
}

async function handleEditSave(): Promise<void> {
  if (!editDraft.id || !editDraft.label.trim()) {
    Message.warning("请输入账号备注名称");
    return;
  }
  await runPoolAction(async () => {
    await store.updateDoubaoAccount(editDraft.id, {
      label: editDraft.label.trim(),
      cdpPort: Number(editDraft.cdpPort),
    });
    editModalOpen.value = false;
  }, "账号备注与端口已保存");
}

async function handleToggleEnabled(row: DoubaoAccountEntry, next: boolean): Promise<void> {
  await runPoolAction(
    () => store.updateDoubaoAccount(row.id, { enabled: next }),
    `[${row.label}] ${next ? "已启用参与轮询" : "已停用（不分配新对话，保留已绑定会话）"}`,
    row.id,
  );
}

async function handleDelete(row: DoubaoAccountEntry): Promise<void> {
  if (row.isDefault) {
    Message.warning("默认主账号不可删除，可通过开关停用轮询");
    return;
  }
  const sessionWarn = row.sessionCount > 0
    ? `该账号当前绑定了 ${row.sessionCount} 条历史会话，删除后这些会话将无法继续续接。`
    : "删除前会自动停止该账号对应的独立隔离工位。";
  const ok = await confirmAction({
    title: "移除豆包账号",
    content: `确定移除「${row.label}」(CDP ${row.cdpPort}) 吗？${sessionWarn}`,
    okText: "移除账号",
    danger: true,
  });
  if (!ok) return;
  await runPoolAction(() => store.deleteDoubaoAccount(row.id), `已移除账号「${row.label}」`, row.id);
}

function primaryQuickAction(row: DoubaoAccountEntry): { key: string; label: string; tone: "neutral" | "warning" | "brand" } {
  if (row.hasVerification || row.status === "needs_verify") {
    return { key: "show", label: "去验证", tone: "warning" };
  }
  if (row.mode === "visible" || row.mode === "logging_in") {
    return { key: "hide", label: "切后台", tone: "brand" };
  }
  if (!row.cdpAlive && !row.running) {
    return { key: "start", label: "启动", tone: "neutral" };
  }
  if (row.loggedIn === false || row.status === "login_required") {
    return { key: "login", label: "登录", tone: "warning" };
  }
  return { key: "show", label: "前台", tone: "neutral" };
}

function handleRowAction(row: DoubaoAccountEntry, action: string): void {
  if (action === "login") {
    void runPoolAction(
      () => store.loginWorker(row.id),
      `已打开「${row.label}」(CDP ${row.cdpPort}) 独立登录窗口，登录成功后自动隐藏回后台`,
      row.id,
    );
  } else if (action === "show") {
    void runPoolAction(
      () => store.showWorker(row.id),
      `已在前台打开「${row.label}」(CDP ${row.cdpPort}) 窗口；完成验证或签到后点「切后台」即可恢复静默`,
      row.id,
    );
  } else if (action === "hide") {
    void runPoolAction(
      () => store.hideWorker(row.id),
      `已将「${row.label}」切回后台静默运行`,
      row.id,
    );
  } else if (action === "start") {
    void runPoolAction(
      () => store.startWorker(row.id),
      `已静默启动「${row.label}」(CDP ${row.cdpPort})`,
      row.id,
    );
  } else if (action === "restart") {
    void runPoolAction(
      () => store.restartWorker(row.id),
      `已重启「${row.label}」(CDP ${row.cdpPort})`,
      row.id,
    );
  } else if (action === "stop") {
    void runPoolAction(
      () => store.stopWorker(row.id),
      `已停止「${row.label}」(CDP ${row.cdpPort})`,
      row.id,
    );
  } else if (action === "reset") {
    void runPoolAction(
      () => store.resetDoubaoAccounts(row.id),
      `已恢复「${row.label}」为可用状态`,
      row.id,
    );
  } else if (action === "edit") {
    openEditModal(row);
  } else if (action === "profile") {
    void store.openTarget("profile", row.id).catch((e) => Message.error(extractErrorMessage(e)));
  } else if (action === "delete") {
    void handleDelete(row);
  }
}
</script>

<template>
  <div class="dm-stack">
    <section class="dm-panel">
      <div class="dm-toolbar dm-toolbar--nowrap">
        <div class="dm-seg" role="radiogroup" aria-label="多账号调度策略">
          <Tooltip v-for="s in strategies" :key="s.value" :content="`${s.label}（实时热生效）`">
            <button
              type="button"
              class="dm-seg__btn"
              :class="{ 'is-active': (pool?.strategy ?? 'round-robin') === s.value }"
              :disabled="busy"
              @click="handleStrategy(s.value)"
            >
              {{ s.shortLabel }}
            </button>
          </Tooltip>
        </div>

        <div class="dm-toolbar__group dm-toolbar__group--tight">
          <Tooltip content="纯后台静默拉起全部已启用账号的隔离工位">
            <Button
              size="small"
              variant="soft"
              tone="neutral"
              :loading="busy && activeRowId === '__all__'"
              :disabled="busy || !accounts.length"
              @click="runPoolAction(() => store.startWorker(), '已静默拉起全部已启用豆包账号工位')"
            >
              <template #icon-before><Play :size="12" /></template>
              全部启动
            </Button>
          </Tooltip>
          <Tooltip content="清除全部账号的冷却与验证暂停标记（请先手动完成前台验证）">
            <Button
              size="small"
              variant="soft"
              tone="neutral"
              :disabled="busy || !accounts.length"
              @click="runPoolAction(() => store.resetDoubaoAccounts(), '已重置全部账号状态为可用')"
            >
              <template #icon-before><RotateCcw :size="12" /></template>
              恢复全部
            </Button>
          </Tooltip>
          <Button
            size="small"
            type="primary"
            :disabled="busy"
            data-testid="dm-add-doubao-account"
            @click="openAddModal"
          >
            <template #icon-before><Plus :size="12" /></template>
            添加账号
          </Button>
        </div>
      </div>

      <div v-if="accounts.length" class="dm-table-wrap">
        <Table :data="accounts" :pagination="false">
          <TableColumn title="账号 / 隔离端口" data-index="label">
            <template #cell="{ record }">
              <div class="dm-key-cell">
                <div style="display: flex; align-items: center; gap: 6px; min-width: 0;">
                  <strong class="dm-ellipsis">{{ (record as DoubaoAccountEntry).label }}</strong>
                  <Tag v-if="(record as DoubaoAccountEntry).isDefault" size="small" color="blue">主</Tag>
                  <span v-if="(record as DoubaoAccountEntry).accountHint" class="dm-meta-chip">
                    {{ (record as DoubaoAccountEntry).accountHint }}
                  </span>
                </div>
                <code class="dm-key-cell__code">
                  CDP :{{ (record as DoubaoAccountEntry).cdpPort }} · {{ (record as DoubaoAccountEntry).id }}
                </code>
                <TypographyParagraph
                  v-if="(record as DoubaoAccountEntry).lastError"
                  :key="(record as DoubaoAccountEntry).lastError"
                  type="danger"
                  class="dm-key-error"
                  :ellipsis="ERROR_ELLIPSIS"
                >
                  {{ (record as DoubaoAccountEntry).lastError }}
                </TypographyParagraph>
              </div>
            </template>
          </TableColumn>

          <TableColumn title="状态" data-index="status" :width="118">
            <template #cell="{ record }">
              <Status
                style="white-space: nowrap;"
                size="small"
                icon
                :type="doubaoAccountBadge(record as DoubaoAccountEntry).type"
                :text="doubaoAccountBadge(record as DoubaoAccountEntry).text"
              />
            </template>
          </TableColumn>

          <TableColumn title="绑定会话" data-index="sessionCount" :width="84">
            <template #cell="{ record }">
              <span class="dm-mono">
                {{ (record as DoubaoAccountEntry).sessionCount }}
                <span v-if="(record as DoubaoAccountEntry).pending > 0" class="dm-hint">
                  (队{{ (record as DoubaoAccountEntry).pending }})
                </span>
              </span>
            </template>
          </TableColumn>

          <TableColumn title="成 / 败" data-index="successCount" :width="68">
            <template #cell="{ record }">
              <span class="dm-mono">
                {{ (record as DoubaoAccountEntry).successCount }} / {{ (record as DoubaoAccountEntry).failCount }}
              </span>
            </template>
          </TableColumn>

          <TableColumn title="最近调用" data-index="lastUsedAt" :width="78">
            <template #cell="{ record }">
              <span class="dm-hint dm-mono">{{ formatShortTime((record as DoubaoAccountEntry).lastUsedAt) }}</span>
            </template>
          </TableColumn>

          <TableColumn title="启用" data-index="enabled" :width="54">
            <template #cell="{ record }">
              <Switch
                :checked="(record as DoubaoAccountEntry).enabled"
                :disabled="busy"
                :aria-label="`切换 ${(record as DoubaoAccountEntry).label} 轮询启用状态`"
                @change="(v: boolean) => handleToggleEnabled(record as DoubaoAccountEntry, v)"
              />
            </template>
          </TableColumn>

          <TableColumn title="操作" data-index="id" :width="96">
            <template #cell="{ record }">
              <div class="dm-panel__actions">
                <Button
                  size="small"
                  variant="text"
                  :tone="primaryQuickAction(record as DoubaoAccountEntry).tone"
                  :loading="busy && activeRowId === (record as DoubaoAccountEntry).id"
                  :disabled="busy"
                  @click="handleRowAction(record as DoubaoAccountEntry, primaryQuickAction(record as DoubaoAccountEntry).key)"
                >
                  {{ primaryQuickAction(record as DoubaoAccountEntry).label }}
                </Button>
                <Dropdown @select="(act: string) => handleRowAction(record as DoubaoAccountEntry, act)">
                  <Button
                    size="small"
                    variant="text"
                    tone="neutral"
                    icon="v-ellipsis"
                    :disabled="busy"
                    aria-label="更多账号操作"
                  />
                  <template #content>
                    <Doption value="login" label="扫码登录 / 切号" icon="v-shield-check" />
                    <Doption value="show" label="前台窗口（验证 / 签到）" icon="v-eye" />
                    <Doption value="hide" label="切回后台静默" icon="v-rotate-ccw" />
                    <Doption value="reset" label="恢复可用（清除状态）" icon="v-refresh-cw" />
                    <Doption value="restart" label="重启该账号工位" icon="v-refresh-cw" />
                    <Doption value="stop" label="停止该账号工位" icon="v-rotate-ccw" />
                    <Doption value="edit" label="修改备注 / CDP 端口" icon="v-settings-2" />
                    <Doption v-if="!isEmbedded" value="profile" label="在 Finder 打开 Profile" icon="v-sliders-horizontal" />
                    <Doption
                      v-if="!(record as DoubaoAccountEntry).isDefault"
                      value="delete"
                      label="移除该账号"
                      icon="v-trash"
                    />
                  </template>
                </Dropdown>
              </div>
            </template>
          </TableColumn>
        </Table>
      </div>

      <div v-else class="dm-empty-card">
        <span class="dm-empty-card__icon"><Users :size="18" /></span>
        <strong class="dm-empty-card__title">暂无豆包账号</strong>
        <p class="dm-empty-card__desc">点击「添加账号」即可创建独立持久化分舱与 CDP 端口。</p>
      </div>

      <div class="dm-table-foot">
        <div v-if="pool" class="dm-table-foot__stats">
          <span class="dm-dot" :class="`is-${poolDotTone}`" />
          <span>
            可用 <strong>{{ pool.summary.healthy }}</strong>/{{ pool.summary.total }}
          </span>
          <span class="dm-table-foot__sep">·</span>
          <span>
            在线 <strong>{{ pool.summary.online }}</strong>
          </span>
          <template v-if="pool.summary.needsVerify > 0">
            <span class="dm-table-foot__sep">·</span>
            <span class="is-err">
              待验证 <strong>{{ pool.summary.needsVerify }}</strong>
            </span>
          </template>
          <template v-if="pool.summary.coolingDown > 0">
            <span class="dm-table-foot__sep">·</span>
            <span class="is-warn">
              冷却 <strong>{{ pool.summary.coolingDown }}</strong>
            </span>
          </template>
        </div>

        <Tooltip :content="ruleTooltip">
          <span class="dm-table-foot__rule">
            <Info :size="12" />
            多号独立分舱 · 会话强绑定 · 热生效
          </span>
        </Tooltip>
      </div>
    </section>

    <!-- 新增豆包账号弹窗 -->
    <ModalDialog
      :open="addModalOpen"
      width="460px"
      aria-label="添加豆包账号"
      aria-modal="true"
      @update:open="(v: boolean) => (addModalOpen = v)"
    >
      <ModalHeader title="添加独立豆包账号" />
      <ModalBody>
        <Form class="dm-form-full" layout="vertical" :model="addDraft">
          <FormItem label="账号备注名称">
            <Input v-model:value="addDraft.label" placeholder="如：豆包小号 #2 / 备用号" />
          </FormItem>

          <div class="dm-form-switch-row" style="margin-top: 4px;">
            <div class="dm-form-switch-row__text">
              <strong>手动指定 CDP 端口</strong>
              <span class="dm-hint">默认自动分配下一个空闲本地端口（推荐，避免冲突）。</span>
            </div>
            <Switch v-model:checked="addDraft.customPort" aria-label="手动指定 CDP 端口" />
          </div>

          <FormItem v-if="addDraft.customPort" label="独立 CDP 调试端口" style="margin-top: 10px;">
            <InputNumber v-model:value="addDraft.cdpPort" :min="1024" :max="65535" :step="1" />
          </FormItem>

          <div class="dm-form-switch-row">
            <div class="dm-form-switch-row__text">
              <strong>创建后立即打开扫码登录窗口</strong>
              <span class="dm-hint">
                每个账号使用完全独立的 {{ isEmbedded ? "WKWebsiteDataStore 持久分舱" : "Chrome Profile 目录" }}，互不串 Cookie；登录完成后自动隐藏回后台。
              </span>
            </div>
            <Switch v-model:checked="addDraft.autoLogin" aria-label="创建后立即打开登录窗口" />
          </div>
        </Form>
      </ModalBody>
      <ModalFooter
        :btns="[
          { key: 'cancel', children: '取消', onClick: () => (addModalOpen = false) },
          { key: 'ok', type: 'primary', children: addDraft.autoLogin ? '创建并扫码登录' : '创建账号', loading: busy, onClick: handleAddAccount },
        ]"
      />
    </ModalDialog>

    <!-- 修改账号备注 / 端口弹窗 -->
    <ModalDialog
      :open="editModalOpen"
      width="420px"
      aria-label="修改豆包账号配置"
      aria-modal="true"
      @update:open="(v: boolean) => (editModalOpen = v)"
    >
      <ModalHeader title="修改豆包账号配置" />
      <ModalBody>
        <Form class="dm-form-full" layout="vertical" :model="editDraft">
          <FormItem label="备注名称">
            <Input v-model:value="editDraft.label" placeholder="输入便于区分的账号备注" />
          </FormItem>
          <FormItem label="独立 CDP 端口（修改后若工位在运行将自动重启切换）">
            <InputNumber v-model:value="editDraft.cdpPort" :min="1024" :max="65535" :step="1" />
          </FormItem>
        </Form>
      </ModalBody>
      <ModalFooter
        :btns="[
          { key: 'cancel', children: '取消', onClick: () => (editModalOpen = false) },
          { key: 'ok', type: 'primary', children: '保存', loading: busy, onClick: handleEditSave },
        ]"
      />
    </ModalDialog>
  </div>
</template>
