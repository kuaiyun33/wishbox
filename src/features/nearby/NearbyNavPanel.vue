<template>
  <div class="nb-nav" :inert="initializing || settingsUnavailable" :aria-busy="initializing">
    <section class="nb-nav__members" aria-label="群成员列表">
      <div class="nb-nav__members-head">
        <button
          type="button"
          class="nb-nav-item nb-nav__members-link"
          :aria-current="section === 'members' ? 'page' : undefined"
          title="查看全部群成员"
          @click="emit('select', 'members')"
        >
          群成员
          <ChevronRight :size="13" aria-hidden="true" />
        </button>
        <VuiSkeleton v-if="initializing" :width="46" :height="10" active round aria-hidden="true" />
        <button
          v-else-if="!settingsUnavailable"
          type="button"
          class="nb-nav-item nb-nav__chat-link"
          :aria-current="section === 'chat' ? 'page' : undefined"
          :aria-label="chatUnread ? `进入群聊，${chatUnread} 条未读消息` : `进入群聊，${onlineLabel}`"
          :title="`进入群聊 · ${onlineLabel}`"
          @click="emit('select', 'chat')"
        >
          <template v-if="chatUnread">
            <MessagesSquare :size="14" aria-hidden="true" />
            <span class="nb-badge">{{ chatUnread > 99 ? "99+" : chatUnread }}</span>
          </template>
          <span v-else>{{ onlineLabel }}</span>
        </button>
        <button
          v-if="desktop && !initializing && !settingsUnavailable"
          type="button"
          class="nb-nav-item nb-nav__join"
          :class="{ 'is-joined': endpoint }"
          aria-label="加入共享群组"
          title="加入共享群组"
          @click="emit('join')"
        >
          <Plus :size="17" aria-hidden="true" />
        </button>
      </div>

      <div class="nb-nav__member-scroll">
        <template v-if="initializing">
          <div v-for="row in 3" :key="row" class="nb-member-row" aria-hidden="true">
            <VuiSkeleton :width="20" :height="18" active round />
            <div class="nb-copy-col">
              <VuiSkeleton :width="row === 2 ? 54 : 74" :height="11" active round />
              <VuiSkeleton :width="38" :height="9" active round />
            </div>
          </div>
        </template>
        <template v-else-if="members.length">
          <template v-for="(group, state) in memberGroups" :key="state">
            <button
              v-if="state === 'offline' && group.length"
              type="button"
              class="nb-nav-item nb-nav__offline"
              :aria-expanded="!offlineCollapsed"
              @click="offlineCollapsed = !offlineCollapsed"
            >
              <ChevronRight :size="13" aria-hidden="true" />
              离线设备 {{ group.length }}
            </button>
            <div v-if="group.length && (state === 'online' || !offlineCollapsed)" :class="`is-${state}`">
              <button
                v-for="member in group"
                :key="member.id"
                type="button"
                class="nb-nav-item nb-member-row"
                :title="`${member.name} · ${member.role} · ${member.presence} · 进入群聊`"
                :aria-label="`${member.name}，${member.role}，${member.presence}，进入群聊`"
                @click="emit('select', 'chat')"
              >
                <span class="nb-member-row__device" aria-hidden="true">
                  <component :is="member.icon" :size="18" />
                  <i v-if="state === 'online'" class="nb-dot is-online" />
                </span>
                <span class="nb-copy-col">
                  <strong>{{ member.name }}</strong>
                  <small>{{ member.role }}<template v-if="member.lastSeen"> · {{ member.lastSeen }}</template></small>
                </span>
              </button>
            </div>
          </template>
        </template>
        <p v-else-if="!settingsUnavailable" class="nb-nav__hint">
          {{ endpoint ? "暂无群成员" : "加入群组后，设备会显示在这里。" }}
        </p>
      </div>
    </section>

    <footer class="nb-nav__foot">
      <nav class="nb-nav__tools" aria-label="传输功能">
        <button
          v-for="item in transferLinks"
          :key="item.section"
          type="button"
          class="nb-nav-item"
          :aria-current="section === item.section ? 'page' : undefined"
          @click="emit('select', item.section)"
        >
          <component :is="item.icon" :size="16" aria-hidden="true" />
          <span>{{ item.label }}</span>
          <span v-if="item.section === 'transfers' && activeTransferCount > 0" class="nb-badge">
            {{ activeTransferCount }}
          </span>
          <ChevronRight :size="14" aria-hidden="true" />
        </button>
      </nav>
      <div v-if="initializing" class="nb-endpoint-row" aria-hidden="true">
        <VuiSkeleton :width="106" :height="10" active round />
      </div>
      <button
        v-else-if="endpoint && !settingsUnavailable"
        type="button"
        class="nb-nav-item nb-endpoint-row"
        :title="`点击复制电脑地址：${endpoint}`"
        :aria-label="`复制电脑地址 ${endpoint}`"
        @click="emit('copyEndpoint')"
      >
        <i class="nb-dot" :class="`is-${status}`" aria-hidden="true" />
        <span>{{ endpoint }}</span>
        <Copy :size="12" aria-hidden="true" />
      </button>
    </footer>
  </div>
</template>

<script setup lang="ts">
import { ArrowRightLeft, ChevronRight, Copy, History, MessagesSquare, Plus, Settings2 } from "@lucide/vue";
import { computed, ref, type Component } from "vue";
import { VuiSkeleton } from "vueui";
import type { NearbyMember } from "../../types/nearby";
import { formatDate, memberDeviceIcon, memberRoleLabel, type NearbySection } from "./format";

/** 共享群组导航与设备列表状态 */
interface NearbyNavProps {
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
}

/** 侧栏设备摘要与完整在线状态 */
interface MemberRow {
  id: string;
  name: string;
  icon: Component;
  role: string;
  lastSeen: string;
  presence: string;
}

const props = defineProps<NearbyNavProps>();
const emit = defineEmits<{
  select: [section: NearbySection];
  join: [];
  copyEndpoint: [];
}>();

/** 侧栏底部传输菜单的展示顺序 */
const transferLinks = [
  { section: "transfers", label: "传输任务", icon: ArrowRightLeft },
  { section: "history", label: "历史记录", icon: History },
  { section: "settings", label: "传输设置", icon: Settings2 },
] as const;

/** 是否收起离线设备 */
const offlineCollapsed = ref(false);

/** 侧栏仅在离开群聊后提示未读消息 */
const chatUnread = computed(() => props.section === "chat" ? 0 : props.unread);

/** 连接中断后不再沿用上次同步的在线标记，组内保留原有顺序 */
const memberGroups = computed(() => {
  const online: MemberRow[] = [];
  const offline: MemberRow[] = [];
  for (const member of props.members) {
    const connected = props.status === "online" && member.isOnline;
    const time = !connected && member.lastSeen ? Date.parse(member.lastSeen) : NaN;
    const lastSeen = Number.isFinite(time) ? formatDate.format(time) : "";
    const group = connected ? online : offline;
    group.push({
      id: member.id,
      name: member.name,
      icon: memberDeviceIcon(member),
      role: memberRoleLabel(member),
      lastSeen,
      presence: connected ? "在线" : lastSeen ? `最后在线 ${lastSeen}` : "离线",
    });
  }
  return { online, offline };
});
</script>
