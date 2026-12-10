/**
 * Bidirectional helpers bridging legacy Markdown / plain-text memos with
 * Tiptap HTML rich-text content (task stats, search text, snippets, import/export).
 * Raw HTML in legacy Markdown notes is escaped before conversion.
 */

function escapeHtml(raw: string): string {
  return raw
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;")
    .replace(/'/g, "&#39;");
}

function decodeHtmlEntities(raw: string): string {
  return raw
    .replace(/&nbsp;/gi, " ")
    .replace(/&lt;/gi, "<")
    .replace(/&gt;/gi, ">")
    .replace(/&quot;/gi, '"')
    .replace(/&#39;/gi, "'")
    .replace(/&#(\d+);/g, (_m, code) => {
      const n = Number(code);
      return Number.isFinite(n) ? String.fromCodePoint(n) : _m;
    })
    .replace(/&#x([0-9a-f]+);/gi, (_m, hex) => {
      const n = parseInt(hex, 16);
      return Number.isFinite(n) ? String.fromCodePoint(n) : _m;
    })
    .replace(/&amp;/gi, "&");
}

function isSafeHttpUrl(raw: string): boolean {
  return /^https?:\/\/\S+$/i.test(raw.trim());
}

/**
 * Detect whether stored memo content is already block-level HTML emitted by Tiptap.
 */
export function isRichHtmlContent(content: string): boolean {
  const trimmed = content.trim();
  if (!trimmed) return false;
  if (/^<hr\s*\/?>$/i.test(trimmed)) return true;
  return (
    /^<(?:p|h[1-6]|ul|ol|li|blockquote|pre|hr|div)(?:\s[^>]*)?>/i.test(trimmed) &&
    /<\/(?:p|h[1-6]|ul|ol|li|blockquote|pre|div)>\s*$|<hr\s*\/?>\s*$/i.test(trimmed)
  );
}

function renderInline(raw: string, autoLinkBareUrls = false): string {
  let out = escapeHtml(raw);
  const tokens: string[] = [];

  // Inline code placeholders
  out = out.replace(/`([^`\n]+)`/g, (_m, code) => {
    const idx = tokens.length;
    tokens.push(`<code>${code}</code>`);
    return `\u0000TOK${idx}\u0000`;
  });

  // Markdown links [label](https://...)
  out = out.replace(/\[([^\]]+)\]\((https?:\/\/[^\s)]+)\)/g, (_m, label, href) => {
    const idx = tokens.length;
    tokens.push(`<a href="${href}" target="_blank" rel="noopener noreferrer">${label}</a>`);
    return `\u0000TOK${idx}\u0000`;
  });

  // Bare http/https URLs in legacy plain-text memos (stop before CJK, spaces, dashes like ——, fullwidth marks)
  if (autoLinkBareUrls) {
    out = out.replace(
      /https?:\/\/[^\s<>"'`\u0000\u3000-\u303f\uff00-\uffef\u4e00-\u9fff—–]+/g,
      (match) => {
        let url = match;
        let trailing = "";
        while (url.length > 8 && /[.,;:!?)]$/.test(url)) {
          if (url.endsWith(")") && (url.match(/\(/g)?.length ?? 0) >= (url.match(/\)/g)?.length ?? 0)) {
            break;
          }
          trailing = url.slice(-1) + trailing;
          url = url.slice(0, -1);
        }
        const idx = tokens.length;
        tokens.push(`<a href="${url}" target="_blank" rel="noopener noreferrer">${url}</a>`);
        return `\u0000TOK${idx}\u0000${trailing}`;
      },
    );
  }

  // Inline emphasis marks
  out = out.replace(/\*\*\*([^*]+)\*\*\*/g, "<strong><em>$1</em></strong>");
  out = out.replace(/\*\*([^*]+)\*\*/g, "<strong>$1</strong>");
  out = out.replace(/\*([^*\n]+)\*/g, "<em>$1</em>");
  out = out.replace(/~~([^~]+)~~/g, "<s>$1</s>");

  for (let pass = 0; pass < 2; pass++) {
    out = out.replace(/\u0000TOK(\d+)\u0000/g, (_m, idx) => tokens[Number(idx)] ?? "");
  }
  return out;
}

/**
 * Convert legacy Markdown / plain-text content to clean Tiptap-compatible HTML.
 */
export function markdownToEditorHtml(content: string): string {
  if (!content.trim()) return "";
  const lines = content.split(/\r?\n/);
  const out: string[] = [];
  let i = 0;

  while (i < lines.length) {
    const line = lines[i];

    // Fenced code block
    const fenceMatch = line.match(/^\s*```(\S*)\s*$/);
    if (fenceMatch) {
      const lang = fenceMatch[1] || "";
      const buf: string[] = [];
      i++;
      while (i < lines.length && !/^\s*```\s*$/.test(lines[i])) {
        buf.push(lines[i]);
        i++;
      }
      i++;
      const classAttr = /^[a-zA-Z0-9_-]+$/.test(lang) ? ` class="language-${lang}"` : "";
      out.push(`<pre><code${classAttr}>${escapeHtml(buf.join("\n"))}</code></pre>`);
      continue;
    }

    // Blank line
    if (!line.trim()) {
      i++;
      continue;
    }

    // Horizontal rule
    if (/^\s*(?:---+|\*\*\*+|___+)\s*$/.test(line)) {
      out.push("<hr>");
      i++;
      continue;
    }

    // Heading
    const headingMatch = line.match(/^(#{1,6})\s+(.+)$/);
    if (headingMatch) {
      const level = Math.min(3, headingMatch[1].length);
      out.push(`<h${level}>${renderInline(headingMatch[2].trim(), true)}</h${level}>`);
      i++;
      continue;
    }

    // Blockquote
    if (/^\s*>\s?/.test(line)) {
      const qLines: string[] = [];
      while (i < lines.length && /^\s*>\s?/.test(lines[i])) {
        qLines.push(lines[i].replace(/^\s*>\s?/, ""));
        i++;
      }
      out.push(`<blockquote><p>${qLines.map((l) => renderInline(l, true)).join("<br>")}</p></blockquote>`);
      continue;
    }

    // Task list items
    if (/^\s*[-*+]\s+\[([ xX])\]\s*/.test(line)) {
      const items: string[] = [];
      while (i < lines.length) {
        const task = lines[i].match(/^\s*[-*+]\s+\[([ xX])\]\s*(.*)$/);
        if (!task) break;
        const checked = task[1].toLowerCase() === "x" ? "true" : "false";
        items.push(`<li data-type="taskItem" data-checked="${checked}"><p>${renderInline(task[2], true)}</p></li>`);
        i++;
      }
      out.push(`<ul data-type="taskList">${items.join("")}</ul>`);
      continue;
    }

    // Unordered list items (stop before task items so both render accurately)
    if (/^\s*[-*+]\s+/.test(line)) {
      const items: string[] = [];
      while (
        i < lines.length &&
        /^\s*[-*+]\s+/.test(lines[i]) &&
        !/^\s*[-*+]\s+\[([ xX])\]\s*/.test(lines[i])
      ) {
        items.push(`<li><p>${renderInline(lines[i].replace(/^\s*[-*+]\s+/, ""), true)}</p></li>`);
        i++;
      }
      out.push(`<ul>${items.join("")}</ul>`);
      continue;
    }

    // Ordered list
    if (/^\s*\d+\.\s+/.test(line)) {
      const items: string[] = [];
      while (i < lines.length && /^\s*\d+\.\s+/.test(lines[i])) {
        items.push(`<li><p>${renderInline(lines[i].replace(/^\s*\d+\.\s+/, ""), true)}</p></li>`);
        i++;
      }
      out.push(`<ol>${items.join("")}</ol>`);
      continue;
    }

    // Paragraph (preserve soft single newlines with <br>)
    const pLines: string[] = [];
    while (
      i < lines.length &&
      lines[i].trim() &&
      !/^\s*```/.test(lines[i]) &&
      !/^#{1,6}\s+/.test(lines[i]) &&
      !/^\s*>\s?/.test(lines[i]) &&
      !/^\s*[-*+]\s+/.test(lines[i]) &&
      !/^\s*\d+\.\s+/.test(lines[i]) &&
      !/^\s*(?:---+|\*\*\*+|___+)\s*$/.test(lines[i])
    ) {
      pLines.push(renderInline(lines[i], true));
      i++;
    }
    out.push(`<p>${pLines.join("<br>")}</p>`);
  }

  return out.join("");
}

export function memoContentToHtml(content: string): string {
  if (!content.trim()) return "";
  if (isRichHtmlContent(content)) return content;
  return markdownToEditorHtml(content);
}

function htmlToPlainText(html: string): string {
  const normalized = html
    .replace(/<\/p>\s*<\/li>/gi, "</li>")
    .replace(/<br\s*\/?>/gi, "\n")
    .replace(/<hr\s*\/?>/gi, "\n---\n")
    .replace(/<li\b[^>]*data-type=["']taskItem["'][^>]*>/gi, (tag) =>
      /data-checked=["']true["']/i.test(tag) ? "[x] " : "[ ] ",
    )
    .replace(/<\/(?:p|div|h[1-6]|li|blockquote|pre|tr)>/gi, "\n")
    .replace(/<[^>]+>/g, "");
  return decodeHtmlEntities(normalized)
    .replace(/\r\n/g, "\n")
    .replace(/\n{3,}/g, "\n\n")
    .replace(/^\n+|\n+$/g, "");
}

export function memoContentToPlainText(content: string): string {
  if (!content) return "";
  if (!isRichHtmlContent(content)) return content;
  return htmlToPlainText(content);
}

export interface TaskStats {
  total: number;
  done: number;
  pending: number;
}

export function countChecklistStats(content: string): TaskStats {
  if (!content) return { total: 0, done: 0, pending: 0 };
  if (isRichHtmlContent(content)) {
    let total = 0;
    let done = 0;
    const re = /<li\b[^>]*data-type=["']taskItem["'][^>]*>/gi;
    let m: RegExpExecArray | null;
    while ((m = re.exec(content)) !== null) {
      total++;
      if (/data-checked=["']true["']/i.test(m[0])) done++;
    }
    return { total, done, pending: total - done };
  }
  let total = 0;
  let done = 0;
  let inFence = false;
  for (const line of content.split(/\r?\n/)) {
    if (/^\s*```/.test(line)) {
      inFence = !inFence;
      continue;
    }
    if (inFence) continue;
    const m = line.match(/^\s*[-*+]\s+\[([ xX])\]\s*/);
    if (m) {
      total++;
      if (m[1].toLowerCase() === "x") done++;
    }
  }
  return { total, done, pending: total - done };
}

export function stripMarkdownSnippet(content: string, maxLen = 110): string {
  let cleaned: string;
  if (isRichHtmlContent(content)) {
    const withoutCode = content.replace(/<pre\b[\s\S]*?<\/pre>/gi, " [代码] ");
    cleaned = htmlToPlainText(withoutCode)
      .replace(/^\[x\]\s+/gm, "☑ ")
      .replace(/^\[ \]\s+/gm, "☐ ")
      .replace(/\s+/g, " ")
      .trim();
  } else {
    cleaned = content
      .replace(/```[\s\S]*?```/g, " [代码] ")
      .replace(/^\s*#{1,6}\s+/gm, "")
      .replace(/^\s*[-*+]\s+\[[xX]\]\s+/gm, "☑ ")
      .replace(/^\s*[-*+]\s+\[ \]\s+/gm, "☐ ")
      .replace(/^\s*[-*+>]\s+/gm, "")
      .replace(/`([^`]+)`/g, "$1")
      .replace(/\*\*([^*]+)\*\*/g, "$1")
      .replace(/\*([^*]+)\*/g, "$1")
      .replace(/~~([^~]+)~~/g, "$1")
      .replace(/\[([^\]]+)\]\([^)]+\)/g, "$1")
      .replace(/\s+/g, " ")
      .trim();
  }
  if (cleaned.length <= maxLen) return cleaned;
  return `${cleaned.slice(0, maxLen).trim()}…`;
}

function serializeNodeToMarkdown(node: Node, indent = ""): string {
  if (node.nodeType === 3) {
    return node.textContent ?? "";
  }
  if (node.nodeType !== 1) return "";
  const el = node as HTMLElement;
  const tag = el.tagName.toLowerCase();
  const childrenText = (childIndent = indent) =>
    Array.from(el.childNodes)
      .map((c) => serializeNodeToMarkdown(c, childIndent))
      .join("");

  switch (tag) {
    case "br":
      return "\n";
    case "hr":
      return "---\n\n";
    case "strong":
    case "b": {
      const inner = childrenText();
      return inner ? `**${inner}**` : "";
    }
    case "em":
    case "i": {
      const inner = childrenText();
      return inner ? `*${inner}*` : "";
    }
    case "s":
    case "del":
    case "strike": {
      const inner = childrenText();
      return inner ? `~~${inner}~~` : "";
    }
    case "u": {
      const inner = childrenText();
      return inner ? `<u>${inner}</u>` : "";
    }
    case "mark": {
      const inner = childrenText();
      return inner ? `==${inner}==` : "";
    }
    case "code": {
      if (el.parentElement?.tagName.toLowerCase() === "pre") {
        return el.textContent ?? "";
      }
      const inner = el.textContent ?? "";
      return inner ? `\`${inner.replace(/`/g, "\\`")}\`` : "";
    }
    case "pre": {
      const codeEl = el.querySelector("code");
      const langMatch = codeEl?.className.match(/language-([a-zA-Z0-9_-]+)/);
      const lang = langMatch?.[1] ?? "";
      const code = (codeEl?.textContent ?? el.textContent ?? "").replace(/\n$/, "");
      return `\`\`\`${lang}\n${code}\n\`\`\`\n\n`;
    }
    case "a": {
      const href = (el.getAttribute("href") || "").trim();
      const label = childrenText().trim();
      if (!href || !isSafeHttpUrl(href)) return label;
      return label && label !== href ? `[${label}](${href})` : href;
    }
    case "h1":
    case "h2":
    case "h3":
    case "h4":
    case "h5":
    case "h6": {
      const level = Number(tag.slice(1));
      return `${"#".repeat(level)} ${childrenText().trim()}\n\n`;
    }
    case "blockquote": {
      const inner = childrenText().trim();
      if (!inner) return "";
      return `${inner.split("\n").map((l) => `> ${l}`).join("\n")}\n\n`;
    }
    case "ul":
    case "ol": {
      const isOrdered = tag === "ol";
      const isTask = el.getAttribute("data-type") === "taskList";
      let index = 1;
      const lines: string[] = [];
      for (const child of Array.from(el.children)) {
        if (child.tagName.toLowerCase() !== "li") continue;
        const checked = child.getAttribute("data-checked") === "true";
        const prefix = isTask ? (checked ? "- [x] " : "- [ ] ") : isOrdered ? `${index++}. ` : "- ";
        const rawParts: string[] = [];
        const nestedParts: string[] = [];
        for (const liChild of Array.from(child.childNodes)) {
          const childTag = liChild.nodeType === 1 ? (liChild as HTMLElement).tagName.toLowerCase() : "";
          if (childTag === "ul" || childTag === "ol") {
            nestedParts.push(serializeNodeToMarkdown(liChild, `${indent}  `).trimEnd());
          } else {
            rawParts.push(serializeNodeToMarkdown(liChild, indent).trimEnd());
          }
        }
        const body = rawParts.join("\n").replace(/^\n+|\n+$/g, "");
        lines.push(`${indent}${prefix}${body.replace(/\n/g, `\n${indent}  `)}`);
        if (nestedParts.length) lines.push(...nestedParts);
      }
      return `${lines.join("\n")}${indent ? "\n" : "\n\n"}`;
    }
    case "p": {
      const inner = childrenText();
      return `${inner}\n\n`;
    }
    default:
      return childrenText();
  }
}

/**
 * Export stored memo content (rich HTML or legacy Markdown) as clean Markdown text.
 */
export function htmlToMarkdown(content: string): string {
  if (!content) return "";
  if (!isRichHtmlContent(content)) return content;
  if (typeof DOMParser === "undefined") {
    return memoContentToPlainText(content);
  }
  const doc = new DOMParser().parseFromString(`<div>${content}</div>`, "text/html");
  const root = doc.body.firstElementChild;
  if (!root) return memoContentToPlainText(content);
  return Array.from(root.childNodes)
    .map((n) => serializeNodeToMarkdown(n))
    .join("")
    .replace(/\n{3,}/g, "\n\n")
    .trim();
}
