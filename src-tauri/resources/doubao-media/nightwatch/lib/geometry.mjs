/**
 * 拖拽轨迹几何。
 *
 * 滑块验证要过的不只是"终点对不对"，还有"过程像不像人"：
 *   - 线性匀速会被直接判机器人；
 *   - 纯随机抖动同样有明显特征；
 *   - 真人轨迹是"起步慢 → 中段快 → 末端减速 + 少量过冲后回调"。
 *
 * 这里用带惯性的缓动 + 分段微抖 + 末端过冲修正来生成轨迹点，
 * 全部是纯函数，可在单测里断言形状（单调性、过冲、落点误差）。
 */

const clamp = (v, lo, hi) => Math.min(hi, Math.max(lo, v))
const easeInOutCubic = (t) => (t < 0.5 ? 4 * t * t * t : 1 - Math.pow(-2 * t + 2, 3) / 2)

/** 可复现的伪随机（mulberry32），便于测试。 */
export function createRandom(seed = 0x9e3779b9) {
  let a = seed >>> 0
  return () => {
    a = (a + 0x6d2b79f5) >>> 0
    let t = a
    t = Math.imul(t ^ (t >>> 15), t | 1)
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61)
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296
  }
}

/**
 * 生成一条从 (x0,y0) 到 (x1,y1) 的鼠标轨迹。
 *
 * @param {object} p
 * @param {number} p.fromX @param {number} p.fromY
 * @param {number} p.toX   @param {number} p.toY
 * @param {number} [p.steps=40]        轨迹点数上限
 * @param {number} [p.jitterPx=1.2]    垂直方向抖动幅度
 * @param {number} [p.overshootPx=4]   过冲距离（会回拉）
 * @param {() => number} [p.random]
 * @returns {{x:number,y:number,t:number}[]} 含起点与终点，t 为 0..1 的归一化进度
 */
export function buildDragTrajectory({
  fromX,
  fromY,
  toX,
  toY,
  steps = 40,
  jitterPx = 1.2,
  overshootPx = 4,
  random = Math.random,
} = {}) {
  const dx = toX - fromX
  const dy = toY - fromY
  const distance = Math.hypot(dx, dy)
  if (!Number.isFinite(distance) || distance < 1) {
    return [
      { x: fromX, y: fromY, t: 0 },
      { x: toX, y: toY, t: 1 },
    ]
  }

  // 距离越远点越密，但有个上限，避免超长拖拽生成上千事件
  const n = clamp(Math.round(steps), 4, 400)
  const overshoot = clamp(overshootPx, 0, 30) * (distance > 30 ? 1 : 0)
  const pts = []

  // 主段：缓动到终点后方 overshoot 处，再回拉
  const mainRatio = overshoot > 0 ? 0.86 : 1
  for (let i = 0; i <= n; i += 1) {
    const raw = i / n
    const t = raw * mainRatio
    const eased = easeInOutCubic(t / mainRatio) * mainRatio
    let px = fromX + dx * eased
    let py = fromY + dy * eased

    // 中段抖动强、两端弱（真人手抖的分布不是均匀的）
    const bell = Math.sin(Math.PI * raw)
    const noise = (random() * 2 - 1) * jitterPx * bell
    const perpX = distance ? -dy / distance : 0
    const perpY = distance ? dx / distance : 0
    px += perpX * noise
    py += perpY * noise + (random() * 2 - 1) * 0.35 * bell

    // 过冲阶段
    if (overshoot > 0 && raw > mainRatio) {
      const back = (raw - mainRatio) / (1 - mainRatio)
      const sign = dx === 0 ? 0 : Math.sign(dx)
      px = fromX + dx + sign * overshoot * (1 - back)
      py = fromY + dy + (dy === 0 ? 0 : Math.sign(dy)) * overshoot * 0.35 * (1 - back)
    }

    pts.push({ x: px, y: py, t: raw })
  }

  // 落点必须精确回到目标，否则滑块对不齐
  pts[pts.length - 1] = { x: toX, y: toY, t: 1 }
  return pts
}

/**
 * 估算每一步之间的延时（毫秒）。
 * 快速段间隔短，起止段间隔长——配合缓动让"速度曲线"更像人。
 */
export function delayForStep(index, total, { minMs = 6, maxMs = 18, random = Math.random } = {}) {
  if (total <= 1) return minMs
  const t = index / (total - 1)
  // 中段最快
  const speed = Math.sin(Math.PI * t)
  const base = maxMs - (maxMs - minMs) * speed
  const jitter = (random() * 2 - 1) * (maxMs - minMs) * 0.15
  return Math.max(1, Math.round(base + jitter))
}

/**
 * 把归一化坐标换算成视口像素。
 * 视觉模型返回的可能是 0..1 归一化，也可能是像素；用 size 判断后统一成像素。
 */
export function toViewportPoint(point, size, { assumeNormalized = null } = {}) {
  const x = Number(point?.x)
  const y = Number(point?.y)
  if (!Number.isFinite(x) || !Number.isFinite(y)) return null
  const vw = Number(size?.width) || 0
  const vh = Number(size?.height) || 0
  const normalized =
    assumeNormalized === null ? x <= 1.0001 && y <= 1.0001 && (x < 1 || y < 1) : Boolean(assumeNormalized)
  if (normalized) return { x: x * vw, y: y * vh }
  return { x, y }
}

/** 点是否落在视口内（留 2px 容差）。 */
export function inViewport(pt, size, pad = 2) {
  if (!pt) return false
  const w = Number(size?.width) || 0
  const h = Number(size?.height) || 0
  return pt.x >= -pad && pt.y >= -pad && pt.x <= w + pad && pt.y <= h + pad
}

/** 两个点的距离，用于判断"是否真的动了"。 */
export function distance(a, b) {
  if (!a || !b) return 0
  return Math.hypot(Number(a.x) - Number(b.x), Number(a.y) - Number(b.y))
}
