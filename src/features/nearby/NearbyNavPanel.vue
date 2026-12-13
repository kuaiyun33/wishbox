<script setup lang="ts">
import { ArrowRightLeft, Copy, History, Plus, Settings2, Users } from "@lucide/vue";
import { computed } from "vue";
import { VuiSkeleton } from "vueui";
import type { NearbyMember } from "../../types/nearby";
import { memberDeviceIcon, memberRoleLabel, type NearbySection } from "./format";

const props = defineProps<{
  section: NearbySection;
  members: NearbyMember[];
  status: "idle" | "connecting" | "online" | "offline";
  onlineLabel: string;
  unread: number;
  activeTransferCount: number;
  endpoint: string;
  desktop: boolean;
  initializing: boolean;
  settingsUnavailable: boolean;
}>();

const emit = defineEmits<{
  select: [section: NearbySection];
  join: [];
  copyEndpoint: [];
}>();

const onlineRatio = computed(() => {
  if (props.status !== "online") return "";
  const online = props.members.filter((item) => item.isOnline).length;
  return `${online}/${props.members.length}`;
});
</script>

<template>
  <div class="nb-nav" :inert="initializing || settingsUnavailable" :aria-busy="initializing">
    <button
      type="button"
      class="nb-nav-item nb-nav-item--primary"
      :class="{ 'is-active': section === 'chat' }"
      :aria-current="section === 'chat' ? 'page' : undefined"
      :title="status === 'online' ? `共享群组 · ${onlineLabel}` : '共享群组'"
      @click="emit('select', 'chat')"
    >
      <Users :size="16" class="nb-nav-item__icon" aria-hidden="true" />
      <span class="nb-nav-item__label">共享群组</span>
      <VuiSkeleton v-if="initializing" :width="24" :height="9" active round aria-hidden="true" />
      <span v-else-if="unread > 0 && section !== 'chat'" class="nb-badge">
        {{ unread > 99 ? "99+" : unread }}
      </span>
      <span v-else-if="onlineRatio" class="nb-nav-item__meta">
        <i class="nb-dot" :class="`is-${status}`" aria-hidden="true" />
        {{ onlineRatio }}
      </span>
    </button>

    <section class="nb-nav__members" aria-label="群成员列表">
      <template v-if="initializing">
        <div class="nb-nav__label" aria-hidden="true">成员</div>
        <div class="nb-nav__member-scroll" aria-hidden="true">
          <div v-for="row in 3" :key="row" class="nb-member-row nb-member-row--skeleton">
            <VuiSkeleton :width="22" circle active />
            <div class="nb-member-row__text">
              <VuiSkeleton :width="row === 2 ? 54 : 74" :height="10" active round />
              <VuiSkeleton :width="38" :height="8" active round />
            </div>
          </div>
        </div>
      </template>
      <template v-else-if="members.length">
        <div class="nb-nav__label">
          <span>成员</span>
          <span>{{ members.length }}</span>
        </div>
        <div class="nb-nav__member-scroll">
          <button
            v-for="member in members"
            :key="member.id"
            type="button"
            class="nb-member-row"
            :class="{ 'is-online': status === 'online' && member.isOnline }"
            :title="`${member.name} · ${memberRoleLabel(member)} · ${status === 'online' && member.isOnline ? '在线' : '离线'}`"
            @click="emit('select', 'members')"
          >
            <component :is="memberDeviceIcon(member)" :size="14" class="nb-member-row__icon" aria-hidden="true" />
            <span class="nb-member-row__text">
              <strong>{{ member.name }}</strong>
              <small>{{ memberRoleLabel(member) }}</small>
            </span>
            <i
              v-if="status === 'online' && member.isOnline"
              class="nb-dot is-online"
              aria-hidden="true"
            />
          </button>
        </div>
      </template>
      <p v-else-if="!settingsUnavailable" class="nb-nav__hint">
        {{ endpoint ? "暂无群成员" : "加入群组后，设备会显示在这里。" }}
      </p>
    </section>

    <footer class="nb-nav__foot">
      <nav class="nb-nav__links" aria-label="群组功能">
        <button
          type="button"
          class="nb-nav-item"
          :class="{ 'is-active': section === 'transfers' }"
          :aria-current="section === 'transfers' ? 'page' : undefined"
          @click="emit('select', 'transfers')"
        >
          <ArrowRightLeft :size="15" class="nb-nav-item__icon" aria-hidden="true" />
          <span class="nb-nav-item__label">传输任务</span>
          <span v-if="activeTransferCount > 0" class="nb-badge">{{ activeTransferCount }}</span>
        </button>

        <button
          type="button"
          class="nb-nav-item"
          :class="{ 'is-active': section === 'history' }"
          :aria-current="section === 'history' ? 'page' : undefined"
          @click="emit('select', 'history')"
        >
          <History :size="15" class="nb-nav-item__icon" aria-hidden="true" />
          <span class="nb-nav-item__label">历史记录</span>
        </button>

        <button
          type="button"
          class="nb-nav-item"
          :class="{ 'is-active': section === 'members' }"
          :aria-current="section === 'members' ? 'page' : undefined"
          @click="emit('select', 'members')"
        >
          <Users :size="15" class="nb-nav-item__icon" aria-hidden="true" />
          <span class="nb-nav-item__label">群成员</span>
          <span v-if="members.length > 0" class="nb-nav-item__count">{{ members.length }}</span>
        </button>

        <div class="nb-nav-split">
          <button
            type="button"
            class="nb-nav-item"
            :class="{ 'is-active': section === 'settings' }"
            :aria-current="section === 'settings' ? 'page' : undefined"
            @click="emit('select', 'settings')"
          >
            <Settings2 :size="15" class="nb-nav-item__icon" aria-hidden="true" />
            <span class="nb-nav-item__label">设置</span>
          </button>
          <button
            v-if="desktop"
            type="button"
            class="nb-bare-btn"
            aria-label="加入共享群组"
            title="加入共享群组"
            @click="emit('join')"
          >
            <Plus :size="15" aria-hidden="true" />
          </button>
        </div>
      </nav>

      <div v-if="initializing" class="nb-endpoint-row nb-endpoint-row--skeleton" aria-hidden="true">
        <VuiSkeleton :width="86" :height="9" active round />
      </div>
      <button
        v-else-if="endpoint && !settingsUnavailable"
        type="button"
        class="nb-endpoint-row"
        :title="`点击复制电脑地址：${endpoint}`"
        @click="emit('copyEndpoint')"
      >
        <i class="nb-dot" :class="`is-${status}`" aria-hidden="true" />
        <span>{{ endpoint }}</span>
        <Copy :size="12" class="nb-endpoint-row__copy" aria-hidden="true" />
      </button>
    </footer>
  </div>
</template>
