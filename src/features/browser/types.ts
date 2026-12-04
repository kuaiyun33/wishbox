/** 系统实际读回的网页协议及 HTML 文件关联。 */
export interface BrowserBindings {
  httpsBundleId: string | null;
  httpBundleId: string | null;
  htmlBundleId: string | null;
  htmlMismatch: boolean;
  agreedBundleId: string | null;
}

export interface BrowserApp {
  bundleId: string;
  name: string;
  iconPngBase64: string;
}

export interface BrowserSnapshot {
  browsers: BrowserApp[];
  bindings: BrowserBindings;
}

export interface BrowserSelection {
  requestedBundleId: string;
  applied: boolean;
  bindings: BrowserBindings;
  warning: string | null;
}
