<template>
  <RouterView v-if="$route.meta.bare" />
  <AppShell v-else />
  <AppDialog v-if="!$route.meta.bare" />
  <VuiMessageWrapper />
</template>

<script lang="ts" src="./App.ts"></script>
