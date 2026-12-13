<script setup lang="ts">
import {
  VuiEmpty as Empty,
  VuiModalBody,
  VuiModalDialog,
  VuiModalFooter,
  VuiModalHeader,
  VuiTag as Tag,
} from "vueui";
import MemberIcon from "../../components/MemberIcon.vue";
import {
  apiServiceIssueTagColor,
  formatQuotaPoolPercent,
  type ApiServiceQuotaPoolSummary,
} from "./api-service-quota-pool";

const visible = defineModel<boolean>("visible", { default: false });

defineProps<{
  summary: ApiServiceQuotaPoolSummary;
}>();
</script>

<template>
  <VuiModalDialog
    :open="visible"
    aria-label="API 服务额度池"
    aria-modal="true"
    width="640px"
    @update:open="val => visible = val"
  >
    <VuiModalHeader title="API 服务额度池" />
    <VuiModalBody>
      <div class="api-card-modal-stack">
        <div v-if="summary.allWindows.length > 0" class="api-quota-modal-summary">
          <div class="api-quota-modal-summary__head">
            <strong>账号池总览（{{ summary.totalMembers }} 个成员）</strong>
            <span>总剩余为同窗口账号剩余百分比之和，便于直观评估池容量</span>
          </div>
          <div class="api-quota-modal-summary__metrics">
            <div v-for="win in summary.allWindows" :key="win.key" class="api-quota-modal-metric">
              <span>{{ win.label }} 总剩余</span>
              <strong>{{ formatQuotaPoolPercent(win.totalPercent) }}</strong>
              <small>均值 {{ formatQuotaPoolPercent(win.averagePercent) }} · {{ win.accountCount }} 个账号</small>
            </div>
          </div>
        </div>

        <Empty
          v-if="!summary.visiblePlans.length"
          description="暂无额度统计，请先添加成员并探测额度"
        />

        <div v-else class="api-quota-plan-list">
          <section v-for="plan in summary.visiblePlans" :key="plan.key" class="api-quota-plan-card">
            <div class="api-quota-plan-card__head">
              <div class="api-quota-plan-card__title">
                <Tag size="small" :color="plan.badgeColor">
                  <template v-if="!plan.isApiKey" #icon><MemberIcon /></template>
                  {{ plan.label }}
                </Tag>
                <strong>{{ plan.availableCount }} / {{ plan.count }} 可用</strong>
              </div>
              <div class="api-quota-plan-card__windows">
                <span v-for="win in plan.windows" :key="win.key" class="api-quota-window-chip">
                  <b>{{ win.label }}</b>
                  <strong>{{ formatQuotaPoolPercent(win.totalPercent) }}</strong>
                  <small>均 {{ formatQuotaPoolPercent(win.averagePercent) }}</small>
                </span>
                <span v-if="!plan.windows.length" class="accounts-muted">无窗口额度数据</span>
              </div>
            </div>

            <div class="api-quota-member-list">
              <div v-for="member in plan.members" :key="member.accountId" class="api-quota-member-row">
                <div class="api-quota-member-row__name">
                  <span :title="member.alias">{{ member.alias }}</span>
                  <small v-if="member.email && member.email !== member.alias" :title="member.email">
                    {{ member.email }}
                  </small>
                </div>
                <div class="api-quota-member-row__right">
                  <Tag v-if="member.issue" size="small" :color="apiServiceIssueTagColor(member.issue.kind)">
                    {{ member.issue.kindLabel }}
                  </Tag>
                  <span v-for="win in member.windows" :key="win.key" class="api-quota-member-pill">
                    {{ win.label }} {{ formatQuotaPoolPercent(win.percent) }}
                  </span>
                  <span v-if="!member.windows.length" class="accounts-muted">—</span>
                </div>
              </div>
            </div>
          </section>
        </div>
      </div>
    </VuiModalBody>
    <VuiModalFooter
      :btns="[{ key: 'close', type: 'primary', children: '确认', onClick: () => { visible = false; } }]"
    />
  </VuiModalDialog>
</template>
