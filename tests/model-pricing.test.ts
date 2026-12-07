import assert from "node:assert/strict";
import test from "node:test";
import {
  PRICING_REFRESH_INTERVAL_DEFAULT,
  describePricingSync,
  modelPricingCandidates,
  pricingRefreshIntervalLabel,
  resolvePricingFromItems,
  snapPricingRefreshIntervalMinutes,
  type ModelPricingItem,
} from "../src/types/modelPricing.ts";

const SAMPLE_ITEMS: ModelPricingItem[] = [
  {
    modelId: "claude-sonnet-4-5",
    displayName: "Claude Sonnet 4.5",
    inputCostPerMillion: "3",
    outputCostPerMillion: "15",
    cacheReadCostPerMillion: "0.3",
    cacheCreationCostPerMillion: "3.75",
    builtin: true,
    updatedAtMs: 1,
  },
  {
    modelId: "gpt-5.4",
    displayName: "GPT-5.4",
    inputCostPerMillion: "2.5",
    outputCostPerMillion: "15",
    cacheReadCostPerMillion: "0.25",
    cacheCreationCostPerMillion: "0",
    builtin: false,
    updatedAtMs: 2,
  },
  {
    modelId: "gemini-3.1-pro-preview",
    displayName: "Gemini 3.1 Pro Preview",
    inputCostPerMillion: "2",
    outputCostPerMillion: "12",
    cacheReadCostPerMillion: "0.2",
    cacheCreationCostPerMillion: "0",
    builtin: true,
    updatedAtMs: 3,
  },
  {
    modelId: "o3-mini",
    displayName: "OpenAI o3-mini",
    inputCostPerMillion: "0.55",
    outputCostPerMillion: "2.2",
    cacheReadCostPerMillion: "0.55",
    cacheCreationCostPerMillion: "0",
    builtin: true,
    updatedAtMs: 4,
  },
];

test("前端剥壳查价可命中供应商前缀、日期、思考等级及 preview 变体且不误伤短 ID", () => {
  const candidates = modelPricingCandidates("anthropic/claude-sonnet-4-5-20250929[1m]");
  assert.ok(candidates.includes("claude-sonnet-4-5"));

  assert.equal(resolvePricingFromItems(SAMPLE_ITEMS, "claude-sonnet-4-5-thinking")?.inputCostPerMillion, "3");
  assert.equal(resolvePricingFromItems(SAMPLE_ITEMS, "openai/gpt-5.4-high")?.inputCostPerMillion, "2.5");
  assert.equal(resolvePricingFromItems(SAMPLE_ITEMS, "gemini-3.1-pro-high")?.modelId, "gemini-3.1-pro-preview");
  assert.equal(resolvePricingFromItems(SAMPLE_ITEMS, "o3"), null);
  assert.equal(resolvePricingFromItems(SAMPLE_ITEMS, "unknown"), null);
});

test("自动刷新间隔吸附与同步结果文案符合规范", () => {
  assert.equal(snapPricingRefreshIntervalMinutes(undefined), PRICING_REFRESH_INTERVAL_DEFAULT);
  assert.equal(snapPricingRefreshIntervalMinutes(1), 5);
  assert.equal(snapPricingRefreshIntervalMinutes(180), 180);
  assert.equal(snapPricingRefreshIntervalMinutes(9999), 720);
  assert.equal(pricingRefreshIntervalLabel(15), "每15分钟刷新");
  assert.equal(pricingRefreshIntervalLabel(180), "每3小时刷新");

  assert.equal(
    describePricingSync({
      source: "models.dev",
      updated: 3,
      added: 12,
      skippedCustom: 1,
      unchanged: 50,
      total: 66,
      syncedAtMs: 1,
      codexLogsRepriced: 0,
    }),
    "已从 models.dev 更新 3 条，新增 12 条，1 条自定义未改",
  );
  assert.equal(
    describePricingSync({
      source: "LiteLLM",
      updated: 0,
      added: 0,
      skippedCustom: 0,
      unchanged: 40,
      total: 40,
      syncedAtMs: 1,
      codexLogsRepriced: 0,
    }),
    "价目已是最新（LiteLLM）",
  );
});
