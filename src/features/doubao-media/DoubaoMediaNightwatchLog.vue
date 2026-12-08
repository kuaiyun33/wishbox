<script setup lang="ts">
import {
  VuiButton as Button, VuiCard as Card, VuiDescription as Description,
  VuiDescriptionItem as DescriptionItem, VuiEmpty as Empty, VuiImagePreview as ImagePreview,
  VuiInput as Input, VuiSelect as Select, VuiSkeleton as Skeleton, VuiStatus as Status,
  VuiTable as Table, VuiTabs as Tabs, VuiTimeLine as TimeLine, VuiTimeLineItem as TimeLineItem,
} from "vueui";
import { Alert, Drawer } from "../shared/account-controls";
import { ArrowRight, CheckCheck, Copy, Image as ImageIcon, ListChecks, RefreshCw, Search, ShieldCheck, ShieldX } from "@lucide/vue";
import { useNightwatchLog, type NightwatchTraceItem } from "./useNightwatchLog";

const props = withDefaults(defineProps<{ baseUrl?: string }>(), { baseUrl: "" });
const {
  loading, errorText, items, keyword, statusFilter, statusOptions, columns, filteredItems,
  passedCount, failedCount, shotCount, selectedItem, selectedId, detailOpen, detailPane, detailTabs,
  detail, detailLoading, detailError, duration, rawLog, shotUrl, shotFile, shotLoading, shotError,
  load, openDetail, openShot, copyRawLog, fmtTime, statusOf, accountLabel, triggerLabel, shotLabel, stepTitle, describeStep,
} = useNightwatchLog(() => props.baseUrl);
</script>

<template>
  <div class="nwlog" data-testid="verification-logs">
    <div class="nwlog__header">
      <div>
        <h3 class="nwlog__title"><ShieldCheck :size="16" />人机验证</h3>
        <p class="nwlog__subtitle">查看验证结果，回溯每一步处理过程。</p>
      </div>
      <Button size="small" variant="soft" tone="neutral" :loading="loading" @click="load">
        <template #icon-before><RefreshCw :size="12" /></template>
        刷新记录
      </Button>
    </div>

    <Alert v-if="errorText" type="error">{{ errorText }}</Alert>

    <template v-else>
      <div class="nwlog__metrics" aria-label="最近验证记录统计">
        <Card type="bordered" padding="12px 14px" class="nwlog__metric">
          <span class="nwlog__metric-label"><ListChecks :size="14" />验证记录</span>
          <strong>{{ loading ? '—' : items.length }}<small>次</small></strong>
        </Card>
        <Card type="bordered" padding="12px 14px" class="nwlog__metric">
          <span class="nwlog__metric-label"><CheckCheck :size="14" />已通过</span>
          <strong class="nwlog__success">{{ loading ? '—' : passedCount }}<small>次</small></strong>
        </Card>
        <Card type="bordered" padding="12px 14px" class="nwlog__metric">
          <span class="nwlog__metric-label"><ShieldX :size="14" />未通过</span>
          <strong :class="{ 'nwlog__warning': failedCount > 0 }">{{ loading ? '—' : failedCount }}<small>次</small></strong>
        </Card>
        <Card type="bordered" padding="12px 14px" class="nwlog__metric">
          <span class="nwlog__metric-label"><ImageIcon :size="14" />截图留档</span>
          <strong>{{ loading ? '—' : shotCount }}<small>张</small></strong>
        </Card>
      </div>

      <div class="nwlog__filters">
        <div class="nwlog__search">
          <Input v-model:value="keyword" placeholder="搜索账号、结果或错误信息" aria-label="搜索验证记录" clearable>
            <template #prefix><Search :size="14" /></template>
          </Input>
        </div>
        <div class="nwlog__filter">
          <Select v-model:value="statusFilter" :options="statusOptions" aria-label="验证结果筛选" />
        </div>
      </div>

      <Skeleton v-if="loading" width="100%" height="240px" active aria-label="正在读取验证记录" />
      <template v-else-if="filteredItems.length">
        <div class="dm-table-wrap nwlog__table">
          <Table :columns="columns" :data-source="filteredItems" row-key="id" size="small" table-layout="fixed" :bordered="false">
            <template #cell-time="{ record }">
              <div class="nwlog__cell">
                <span class="nwlog__time">{{ fmtTime(record.trace?.startedAt) }}</span>
                <span class="nwlog__secondary">{{ triggerLabel(record.trace?.trigger) }}</span>
              </div>
            </template>
            <template #cell-account="{ record }">
              <div class="nwlog__cell">
                <strong class="nwlog__account" :title="accountLabel(record as NightwatchTraceItem)">{{ accountLabel(record as NightwatchTraceItem) }}</strong>
                <span class="nwlog__secondary">工位 :{{ record.trace?.cdpPort || '—' }}</span>
              </div>
            </template>
            <template #cell-status="{ record }">
              <Status size="small" icon :type="statusOf(record as NightwatchTraceItem).type" :text="statusOf(record as NightwatchTraceItem).text" />
            </template>
            <template #cell-evidence="{ record }">
              <div class="nwlog__cell">
                <span>{{ record.trace?.steps || 0 }} 个步骤</span>
                <span class="nwlog__secondary">{{ record.shots.length }} 张截图</span>
              </div>
            </template>
            <template #cell-actions="{ record }">
              <Button size="small" variant="text" tone="brand" :aria-label="`查看 ${accountLabel(record as NightwatchTraceItem)} ${fmtTime(record.trace?.startedAt)} 的验证详情`" @click="openDetail(record.id)">
                详情<template #icon-after><ArrowRight :size="12" /></template>
              </Button>
            </template>
          </Table>
        </div>
        <div class="nwlog__footnote">显示 {{ filteredItems.length }} 条记录<span>最近 50 次验证</span></div>
      </template>
      <Empty v-else :image="false" :description="items.length ? '没有符合条件的验证记录' : '暂无验证记录，首次处理人机验证后会显示在这里'">
        <Button v-if="items.length" size="small" variant="text" @click="keyword = ''; statusFilter = 'all'">重置筛选</Button>
      </Empty>
    </template>

    <Drawer v-model:visible="detailOpen" title="验证详情" :width="'min(760px, 100vw)'" :footer="false" unmount-on-close>
      <div v-if="selectedItem" class="nwlog-detail">
        <div class="nwlog-detail__header">
          <div>
            <span class="nwlog__secondary">验证账号</span>
            <h3 class="nwlog-detail__account">{{ accountLabel(selectedItem) }}</h3>
          </div>
          <Status icon :type="statusOf(selectedItem).type" :text="statusOf(selectedItem).text" />
        </div>
        <Card type="bordered" padding="14px 16px">
          <Description :grid="2" layout="vertical" :row-space="12" :colum-space="16">
            <DescriptionItem label="开始时间">{{ fmtTime(selectedItem.trace?.startedAt) }}</DescriptionItem>
            <DescriptionItem label="处理耗时">{{ duration }}</DescriptionItem>
            <DescriptionItem label="触发方式">{{ triggerLabel(selectedItem.trace?.trigger) }}</DescriptionItem>
            <DescriptionItem label="隔离工位">:{{ selectedItem.trace?.cdpPort || '—' }}</DescriptionItem>
          </Description>
        </Card>
        <Alert v-if="selectedItem.result?.error" :type="statusOf(selectedItem).type === 'warning' ? 'warning' : 'error'">{{ selectedItem.result.error }}</Alert>
        <Skeleton v-if="detailLoading" width="100%" height="260px" active aria-label="正在读取验证详情" />
        <div v-else-if="detailError" class="nwlog-detail__error">
          <Alert type="error">{{ detailError }}</Alert>
          <Button size="small" variant="soft" tone="neutral" @click="openDetail(selectedId)">重试读取</Button>
        </div>
        <Tabs v-else-if="detail" v-model:active-name="detailPane" :options="detailTabs" size="small">
          <template #content="{ value }">
            <div v-if="value === 'timeline'" class="nwlog-detail__pane">
              <TimeLine v-if="detail.trace.timeline?.length" class="nwlog-detail__timeline">
                <TimeLineItem
                  v-for="(step, index) in detail.trace.timeline"
                  :key="step.seq ?? index"
                  :title="stepTitle(step)"
                  :time="fmtTime(step.at, true)"
                  :type="step.error ? 'error' : step.passed ? 'success' : 'normal'"
                >
                  <p class="nwlog-detail__step">{{ describeStep(step) }}</p>
                  <Button v-if="typeof step.file === 'string' && selectedItem.shots.includes(step.file)" size="small" variant="text" tone="brand" @click="openShot(step.file); detailPane = 'screenshots'">
                    <template #icon-before><ImageIcon :size="12" /></template>查看画面
                  </Button>
                </TimeLineItem>
              </TimeLine>
              <Empty v-else :image="false" description="这次验证没有时间线记录" />
            </div>
            <div v-else-if="value === 'screenshots'" class="nwlog-detail__pane">
              <template v-if="selectedItem.shots.length">
                <div class="nwlog-detail__shot-tabs">
                  <Button v-for="(file, index) in selectedItem.shots" :key="file" size="small" :variant="shotFile === file ? 'soft' : 'outline'" :tone="shotFile === file ? 'brand' : 'neutral'" :aria-pressed="shotFile === file" @click="openShot(file)">
                    {{ index + 1 }} · {{ shotLabel(file) }}
                  </Button>
                </div>
                <Skeleton v-if="shotLoading" width="100%" height="320px" active aria-label="正在读取截图" />
                <div v-else-if="shotError" class="nwlog-detail__error">
                  <Alert type="error">截图读取失败：{{ shotError }}</Alert>
                  <Button size="small" variant="soft" tone="neutral" @click="openShot(shotFile)">重新读取截图</Button>
                </div>
                <div v-else-if="shotUrl" class="nwlog-detail__preview">
                  <ImagePreview :src="shotUrl" :alt="shotLabel(shotFile)" width="100%" height="320px" fit="contain" />
                  <div class="nwlog__footnote"><span>{{ shotLabel(shotFile) }}</span><span>点击图片放大查看</span></div>
                </div>
              </template>
              <Empty v-else :image="false" description="这次验证没有保存截图" />
            </div>
            <div v-else class="nwlog-detail__pane">
              <div class="nwlog__header">
                <span class="nwlog__secondary">完整时间线、AI 判断与最终结果</span>
                <Button size="small" variant="soft" tone="neutral" @click="copyRawLog">
                  <template #icon-before><Copy :size="12" /></template>复制日志
                </Button>
              </div>
              <pre class="nwlog-detail__json">{{ rawLog }}</pre>
              <Description layout="vertical">
                <DescriptionItem label="记录目录"><span class="nwlog-detail__path">{{ selectedItem.dir }}</span></DescriptionItem>
              </Description>
            </div>
          </template>
        </Tabs>
      </div>
    </Drawer>
  </div>
</template>

<style scoped lang="less" src="./nightwatch-log.less"></style>
