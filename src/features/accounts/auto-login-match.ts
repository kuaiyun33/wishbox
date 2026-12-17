import type { AutoLoginJob, SavedLoginRow } from "../../types/autoLogin.ts";

/** 待匹配「Codex 登录」已存凭据的账号摘要。 */
export interface AutoLoginMatchTarget {
  accountId?: string | null;
  email?: string | null;
  isApiKey?: boolean;
}

/** 一键重新登录按钮的状态文案与模式。 */
export interface AutoLoginButtonState {
  mode: "idle" | "running" | "pending";
  label: string;
  compactLabel: string;
  tooltip: string;
}

/** 根据账号 ID 或邮箱（忽略大小写）匹配「Codex 登录」已保存的本地加密凭据。 */
export function findSavedAutoLogin(
  target: AutoLoginMatchTarget | null | undefined,
  savedRows: readonly SavedLoginRow[],
): SavedLoginRow | null {
  if (!target || target.isApiKey || !savedRows.length) return null;
  const accountId = target.accountId?.trim() || "";
  const normalizedEmail = target.email?.trim().toLowerCase() || "";
  if (accountId) {
    const byProfile = savedRows.find((row) => row.profileId === accountId);
    if (byProfile) return byProfile;
  }
  if (normalizedEmail) {
    const byEmail = savedRows.find(
      (row) => row.email.trim().toLowerCase() === normalizedEmail,
    );
    if (byEmail) return byEmail;
  }
  return null;
}

/** 查找指定邮箱在自动登录队列中最新的活跃任务（排队中 / 登录中 / 等待验证码）。 */
export function findActiveAutoLoginJob(
  email: string | null | undefined,
  jobs: readonly AutoLoginJob[],
): AutoLoginJob | null {
  const normalizedEmail = email?.trim().toLowerCase() || "";
  if (!normalizedEmail || !jobs.length) return null;
  for (let i = jobs.length - 1; i >= 0; i -= 1) {
    const job = jobs[i];
    if (
      job.email.trim().toLowerCase() === normalizedEmail &&
      (job.status === "queued" || job.status === "running" || job.status === "pending")
    ) {
      return job;
    }
  }
  return null;
}

/** 根据当前活跃任务状态生成一键重新登录按钮文案与提示。 */
export function describeAutoLoginButtonState(
  job: AutoLoginJob | null,
  saved?: SavedLoginRow | null,
): AutoLoginButtonState {
  if (job?.status === "pending") {
    return {
      mode: "pending",
      label: "补录验证码",
      compactLabel: "补录验证码",
      tooltip: `${job.email} 正在等待邮箱验证码，点击前往「Codex 登录」补录`,
    };
  }
  if (job && (job.status === "queued" || job.status === "running")) {
    const phaseText =
      job.message?.trim() || (job.status === "queued" ? "排队等待登录" : "正在后台重新登录");
    return {
      mode: "running",
      label: job.status === "queued" ? "排队中…" : "登录中…",
      compactLabel: job.status === "queued" ? "排队中" : "登录中",
      tooltip: `${job.email}：${phaseText}（点击前往「Codex 登录」查看进度）`,
    };
  }
  const emailNote = saved?.email ? `（${saved.email}）` : "";
  const bannedHint =
    saved?.errorCode === "banned" ? "；上次登录提示封禁/停用，可再次尝试验证" : "";
  return {
    mode: "idle",
    label: "一键重新登录",
    compactLabel: "重新登录",
    tooltip: `已在「Codex 登录」保存凭据${emailNote}，点击直接后台自动重新登录${bannedHint}`,
  };
}
