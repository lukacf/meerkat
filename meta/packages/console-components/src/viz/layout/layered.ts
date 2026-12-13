// The layered layout (WorkGraph, design spec A3.9 and B2): a DAG laid out
// left to right inside frames. Rank is the longest path over `blocks` edges
// among the items of one frame; two barycentre sweeps order each rank; rows
// follow the predecessors so chains run straight, and a link that skips a
// rank keeps its row clear in the ranks between. Frames stack vertically,
// nest up to depth 2 (their child frames sit below their own items) and
// collapse to their header. A node's `rank` pins its column (fixed columns).
// With `wrapLoose`, cards that have no link to another card of their block
// wrap into a grid at the layout's width, under the block's linked cards.

import { ITEM_TITLE_INSET, ITEM_TITLE_LINE, frameHeaderHeight, itemCardSize } from "./geometry";
import type {
  EdgeRoute,
  GraphLayout,
  LayoutEdge,
  LayoutFrameInput,
  LayoutNode,
  LayoutOptions,
  LayoutPoint,
  PlacedFrame,
} from "./types";
import { compareNodes, emptyLayout } from "./types";
import type { VizNodeBox } from "../graph/types";

export const LAYERED = {
  rankGap: 64,
  rowGap: 12,
  padX: 16,
  padBottom: 16,
  frameGap: 16,
  nestedGap: 12,
  pad: 32,
  maxDepth: 2,
  /** A mark's label to its right, in fixed-column layouts (Routing). */
  markLabelGap: 8,
  minMarkRow: 24,
  /** Between two columns of wrapped cards: no link runs there. */
  wrapGap: 16,
  /** Between a block's linked cards and its wrapped ones. */
  wrapTop: 16,
  /** Columns of wrapped cards when the layout is given no width. */
  wrapColumns: 4,
  /** Comfortable reading width of a single wrapped card. */
  maxLooseWidth: 320,
} as const;

interface Block {
  /** Centres relative to the block's top-left. */
  centres: Map<string, VizNodeBox>;
  wrappedCards?: number;
  w: number;
  h: number;
}

/** Longest-path ranks over `blocks` edges; pinned ranks stay; cycles fall back to their placed predecessors. */
export function rankItems(items: readonly LayoutNode[], edges: readonly LayoutEdge[]): Map<string, number> {
  const ids = new Set(items.map((node) => node.id));
  const preds = new Map<string, string[]>(items.map((node) => [node.id, []]));
  const succs = new Map<string, string[]>(items.map((node) => [node.id, []]));
  const seen = new Set<string>();
  for (const edge of edges) {
    if (edge.relation !== "blocks" || edge.from === edge.to) continue;
    if (!ids.has(edge.from) || !ids.has(edge.to)) continue;
    const key = `${edge.from}\u0000${edge.to}`;
    if (seen.has(key)) continue;
    seen.add(key);
    preds.get(edge.to)!.push(edge.from);
    succs.get(edge.from)!.push(edge.to);
  }
  const pinned = new Map<string, number>();
  for (const node of items) {
    if (typeof node.rank === "number" && Number.isFinite(node.rank) && node.rank >= 0) pinned.set(node.id, Math.floor(node.rank));
  }
  const rank = new Map<string, number>();
  const remaining = new Map<string, number>(items.map((node) => [node.id, preds.get(node.id)!.length]));
  const queue = [...items].sort(compareNodes).filter((node) => remaining.get(node.id) === 0).map((node) => node.id);
  const order = new Map(items.map((node, index) => [node.id, index]));
  for (let index = 0; index < queue.length; index += 1) {
    const id = queue[index];
    let value = pinned.get(id);
    if (value === undefined) {
      value = 0;
      for (const pred of preds.get(id)!) value = Math.max(value, (rank.get(pred) ?? 0) + 1);
    }
    rank.set(id, value);
    for (const next of succs.get(id)!) {
      const left = remaining.get(next)! - 1;
      remaining.set(next, left);
      if (left === 0) queue.push(next);
    }
  }
  // Cycles: rank after the predecessors already placed, in input order.
  const unplaced = items.filter((node) => !rank.has(node.id)).sort((a, b) => order.get(a.id)! - order.get(b.id)!);
  for (const node of unplaced) {
    let value = pinned.get(node.id);
    if (value === undefined) {
      value = 0;
      for (const pred of preds.get(node.id)!) {
        const placed = rank.get(pred);
        if (placed !== undefined) value = Math.max(value, placed + 1);
      }
    }
    rank.set(node.id, value);
  }
  return rank;
}

/** Orders each rank by two barycentre sweeps (down, then up) to cut crossings. */
export function orderRanks(
  items: readonly LayoutNode[],
  edges: readonly LayoutEdge[],
  rank: ReadonlyMap<string, number>,
): string[][] {
  const maxRank = Math.max(0, ...rank.values());
  const layers: LayoutNode[][] = Array.from({ length: maxRank + 1 }, () => []);
  for (const node of items) layers[rank.get(node.id) ?? 0].push(node);
  for (const layer of layers) layer.sort(compareNodes);
  const ids = new Set(items.map((node) => node.id));
  const preds = new Map<string, string[]>();
  const succs = new Map<string, string[]>();
  for (const edge of edges) {
    if (edge.from === edge.to || !ids.has(edge.from) || !ids.has(edge.to)) continue;
    const fromRank = rank.get(edge.from) ?? 0;
    const toRank = rank.get(edge.to) ?? 0;
    if (fromRank === toRank) continue;
    const [lo, hi] = fromRank < toRank ? [edge.from, edge.to] : [edge.to, edge.from];
    (preds.get(hi) ?? preds.set(hi, []).get(hi)!).push(lo);
    (succs.get(lo) ?? succs.set(lo, []).get(lo)!).push(hi);
  }
  const position = new Map<string, number>();
  const index = (layer: LayoutNode[]) => {
    layer.forEach((node, i) => position.set(node.id, i / layer.length));
  };
  layers.forEach(index);
  const sweep = (layer: LayoutNode[], neighbours: Map<string, string[]>) => {
    const keyed = layer.map((node, i) => {
      const list = neighbours.get(node.id) ?? [];
      const bary = list.length > 0
        ? list.reduce((sum, id) => sum + (position.get(id) ?? 0), 0) / list.length
        : i / Math.max(1, layer.length);
      return { node, bary, i };
    });
    keyed.sort((a, b) => a.bary - b.bary || a.i - b.i);
    return keyed.map((entry) => entry.node);
  };
  for (let r = 1; r < layers.length; r += 1) {
    if (layers[r].length < 2) continue;
    layers[r] = sweep(layers[r], preds);
    index(layers[r]);
  }
  for (let r = layers.length - 2; r >= 0; r -= 1) {
    if (layers[r].length < 2) continue;
    layers[r] = sweep(layers[r], succs);
    index(layers[r]);
  }
  return layers.map((layer) => layer.map((node) => node.id));
}

const isCard = (node: LayoutNode) => node.kind === "item" || node.kind === "goal";

function cardHeight(node: LayoutNode, width: number = node.w): number {
  return node.itemTitleWidth !== undefined && node.itemTitleWidth > width - ITEM_TITLE_INSET
    ? node.h + ITEM_TITLE_LINE : node.h;
}

interface GridSize {
  width: number;
  minW: number;
  minH: number;
}

/**
 * The linked part of a block: ranks left to right, rows following the
 * predecessors. With `clearSkips`, a link that skips ranks runs straight
 * along its lower end's row: the node it leads to follows that end, and the
 * ranks between leave that row free.
 */
function layoutLinked(items: readonly LayoutNode[], edges: readonly LayoutEdge[], clearSkips: boolean, grid?: GridSize): Block {
  if (items.length === 0) return { centres: new Map(), w: 0, h: 0 };
  const rank = rankItems(items, edges);
  const layers = orderRanks(items, edges, rank);
  // A short dependency chain above the grid can use the same label
  // size. Never make a long chain wider than it was to achieve that.
  if (grid) {
    const room = Math.floor((grid.width + LAYERED.rankGap) / layers.length) - LAYERED.rankGap;
    const minW = Math.min(grid.minW, room);
    items = items.map(node => isCard(node)
      ? { ...node, w: Math.max(node.w, minW), h: Math.max(node.h, grid.minH) }
      : node);
  }
  const byId = new Map(items.map((node) => [node.id, node]));
  const preds = new Map<string, string[]>();
  // All links leaving one card reserve the same row. Record only the
  // furthest destination, even when a link crosses hundreds of columns.
  const furthest = new Map<string, number>();
  for (const edge of edges) {
    if (!byId.has(edge.from) || !byId.has(edge.to) || edge.from === edge.to) continue;
    const a = rank.get(edge.from) ?? 0;
    const b = rank.get(edge.to) ?? 0;
    if (a === b) continue;
    const [lo, hi] = a < b ? [edge.from, edge.to] : [edge.to, edge.from];
    (preds.get(hi) ?? preds.set(hi, []).get(hi)!).push(lo);
    if (clearSkips && Math.abs(a - b) > 1) furthest.set(lo, Math.max(a, b, furthest.get(lo) ?? 0));
  }
  // Rows: follow the mean row of the predecessors (of the ones furthest
  // back, when links that skip ranks are kept clear), keeping the rank's order.
  const row = new Map<string, number>();
  const reservedUntil = new Map<number, number>();
  layers.forEach((layer, r) => {
    let previous = -1;
    for (const id of layer) {
      let placed = (preds.get(id) ?? []).filter((pred) => row.has(pred));
      if (clearSkips && placed.length > 1) {
        let far = Number.POSITIVE_INFINITY;
        for (const pred of placed) far = Math.min(far, rank.get(pred) ?? 0);
        placed = placed.filter((pred) => (rank.get(pred) ?? 0) === far);
      }
      const desired = placed.length > 0
        ? Math.round(placed.reduce((sum, pred) => sum + row.get(pred)!, 0) / placed.length)
        : previous + 1;
      let value = Math.max(desired, previous + 1);
      while ((reservedUntil.get(value) ?? 0) > r) value += 1;
      row.set(id, value);
      const until = furthest.get(id);
      if (until !== undefined) reservedUntil.set(value, until);
      previous = value;
    }
  });
  const colWidth = layers.map((layer) =>
    Math.max(0, ...layer.map((id) => {
      const node = byId.get(id)!;
      return isCard(node) ? node.w : node.w + LAYERED.markLabelGap + node.labelWidth;
    })),
  );
  const rowHeight = Math.max(LAYERED.minMarkRow, ...items.map((node) => cardHeight(node)));
  const colX: number[] = [];
  let x = 0;
  for (let r = 0; r < layers.length; r += 1) {
    colX.push(x);
    x += colWidth[r] + (r < layers.length - 1 ? LAYERED.rankGap : 0);
  }
  const centres = new Map<string, VizNodeBox>();
  let maxRow = 0;
  layers.forEach((layer, r) => {
    for (const id of layer) {
      const node = byId.get(id)!;
      const rowIndex = row.get(id) ?? 0;
      maxRow = Math.max(maxRow, rowIndex);
      centres.set(id, {
        id, w: node.w, h: cardHeight(node),
        x: colX[r] + node.w / 2,
        y: rowIndex * (rowHeight + LAYERED.rowGap) + rowHeight / 2,
      });
    }
  });
  return { centres, w: x, h: (maxRow + 1) * rowHeight + maxRow * LAYERED.rowGap };
}

/**
 * One block (a frame's items, or the items outside every frame). With a
 * `wrapWidth`, the cards that have no link to another node of the block
 * wrap into a grid that wide, in reading order, under the linked ones;
 * marks and pinned nodes keep their columns.
 */
function layoutBlock(
  items: readonly LayoutNode[],
  edges: readonly LayoutEdge[],
  wrapWidth: number | null,
  clearSkips: boolean,
  scale: number,
): Block {
  if (items.length === 0) return { centres: new Map(), w: 0, h: 0 };
  if (wrapWidth === null) return layoutLinked(items, edges, clearSkips);
  const ids = new Set(items.map((node) => node.id));
  const linked = new Set<string>();
  for (const edge of edges) {
    if (edge.from === edge.to || !ids.has(edge.from) || !ids.has(edge.to)) continue;
    linked.add(edge.from);
    linked.add(edge.to);
  }
  const stays = (node: LayoutNode) => linked.has(node.id) || !isCard(node) || typeof node.rank === "number";
  const loose = items.filter((node) => !stays(node)).sort(compareNodes);
  // As more columns fit, stop shrinking a title at the width of
  // a short name and keep a clickable target at the smallest zoom.
  const grid = scale < 1 ? { width: wrapWidth, minW: Math.ceil(128 / scale), minH: Math.ceil(24 / scale) } : undefined;
  const block = layoutLinked(items.filter(stays), edges, clearSkips, grid);
  if (loose.length === 0) return block;
  const minimum = Math.max(grid?.minW ?? 0, ...loose.map((node) => node.w));
  const columns = Math.max(1, Math.floor((wrapWidth + LAYERED.wrapGap) / (minimum + LAYERED.wrapGap)));
  const across = Math.min(columns, loose.length);
  // A phone often fits a single card. Spend any spare space on its
  // title before deciding whether the row needs a second line.
  const fluid = scale < 1 || loose.every(node => node.itemTitleWidth !== undefined);
  const cellW = fluid
    ? Math.max(minimum, Math.min(LAYERED.maxLooseWidth / scale, Math.floor((wrapWidth + LAYERED.wrapGap) / across) - LAYERED.wrapGap))
    : minimum;
  const centres = new Map(block.centres);
  let y = block.h > 0 ? block.h + LAYERED.wrapTop : 0;
  const fixedH = fluid ? grid?.minH ?? 0 : Math.max(LAYERED.minMarkRow, ...loose.map(node => node.h));
  for (let first = 0; first < loose.length; first += columns) {
    const end = Math.min(first + columns, loose.length);
    let cellH = fixedH;
    if (fluid) {
      for (let i = first; i < end; i++) cellH = Math.max(cellH, cardHeight(loose[i], cellW));
    }
    for (let i = first; i < end; i++) {
      const node = loose[i];
      const w = fluid ? cellW : node.w;
      centres.set(node.id, {
        id: node.id, w, h: fluid ? cellH : node.h,
        x: (i - first) * (cellW + LAYERED.wrapGap) + w / 2,
        y: y + cellH / 2,
      });
    }
    y += cellH + LAYERED.rowGap;
  }
  return {
    centres,
    wrappedCards: loose.length,
    w: Math.max(block.w, across * cellW + (across - 1) * LAYERED.wrapGap),
    h: y - LAYERED.rowGap,
  };
}

interface FrameTree {
  frame: LayoutFrameInput;
  depth: number;
  children: FrameTree[];
  items: LayoutNode[];
  edges: LayoutEdge[];
}

interface FrameBox {
  w: number;
  h: number;
  /** Adjacent short frames share a row height. */
  place: (x: number, y: number, width: number, rowHeight?: number) => void;
}

/** A cubic route between two boxes: side to side when apart, else bottom to top. */
export function routeBetween(from: VizNodeBox, to: VizNodeBox): EdgeRoute {
  const fx0 = from.x - from.w / 2;
  const fx1 = from.x + from.w / 2;
  const tx0 = to.x - to.w / 2;
  const tx1 = to.x + to.w / 2;
  let start: LayoutPoint;
  let end: LayoutPoint;
  if (tx0 > fx1) {
    start = { x: fx1, y: from.y };
    end = { x: tx0, y: to.y };
  } else if (tx1 < fx0) {
    start = { x: fx0, y: from.y };
    end = { x: tx1, y: to.y };
  } else {
    // Overlapping columns: leave through the bottom (or top) at a shared x.
    const x = Math.min(Math.min(fx1, tx1), Math.max(Math.max(fx0, tx0), (from.x + to.x) / 2));
    const down = to.y >= from.y;
    start = { x, y: from.y + (down ? from.h / 2 : -from.h / 2) };
    end = { x, y: to.y + (down ? -to.h / 2 : to.h / 2) };
  }
  const horizontal = Math.abs(end.x - start.x) >= Math.abs(end.y - start.y) && (tx0 > fx1 || tx1 < fx0);
  const span = horizontal ? Math.abs(end.x - start.x) : Math.abs(end.y - start.y);
  const bend = Math.max(24, span * 0.4);
  const sx = Math.sign(end.x - start.x) || 1;
  const sy = Math.sign(end.y - start.y) || 1;
  const c1 = horizontal ? { x: start.x + sx * bend, y: start.y } : { x: start.x, y: start.y + sy * bend };
  const c2 = horizontal ? { x: end.x - sx * bend, y: end.y } : { x: end.x, y: end.y - sy * bend };
  return [start, c1, c2, end];
}

export function layoutLayered(
  nodes: readonly LayoutNode[],
  edges: readonly LayoutEdge[],
  frames: readonly LayoutFrameInput[],
  options: LayoutOptions,
): GraphLayout {
  const layout = emptyLayout("layered");
  if (nodes.length === 0) return layout;
  const scale = options.looseScale && options.looseScale > 0 && options.looseScale < 1 ? options.looseScale : 1;
  const header = Math.max(frameHeaderHeight(options.density), Math.ceil(22 / scale));
  const card = itemCardSize(options.density);
  const clearSkips = options.clearSkippedRows === true;
  /**
   * The width cards wrap in at a frame depth (0: outside every frame), or
   * null when the layout does not wrap: the view's width less the frames'
   * padding, or a fixed number of cards when no width is given.
   */
  const wrapWidthAt = (depth: number): number | null => {
    if (!options.wrapLoose) return null;
    if (!(options.width > 0)) return LAYERED.wrapColumns * card.w + (LAYERED.wrapColumns - 1) * LAYERED.wrapGap;
    return Math.max(card.w, options.width - 2 * LAYERED.padX * depth);
  };

  // The frame tree, with depth capped: a deeper frame merges into its
  // depth-2 ancestor, whose items it joins.
  const inputs = new Map<string, LayoutFrameInput>();
  frames.forEach((frame) => {
    if (!inputs.has(frame.id)) inputs.set(frame.id, frame);
  });
  const frameIndex = new Map([...inputs.keys()].map((id, index) => [id, index]));
  const declaredParent = (id: string): string | undefined => {
    const parent = inputs.get(id)?.parent;
    return parent !== undefined && parent !== id && inputs.has(parent) ? parent : undefined;
  };
  // Resolve each chain once. A cycle makes each of its members a
  // root, while a child entering the cycle keeps its declared parent.
  const placements = new Map<string, { drawn: string; depth: number }>();
  for (const start of inputs.keys()) {
    if (placements.has(start)) continue;
    const path: string[] = [];
    const visited = new Map<string, number>();
    let id: string | undefined = start;
    while (id !== undefined && !placements.has(id)) {
      const cycle = visited.get(id);
      if (cycle !== undefined) {
        for (const root of path.splice(cycle)) placements.set(root, { drawn: root, depth: 1 });
        break;
      }
      visited.set(id, path.length);
      path.push(id);
      id = declaredParent(id);
    }
    let previous = id === undefined ? undefined : placements.get(id);
    for (let i = path.length - 1; i >= 0; i--) {
      const current = path[i];
      if (!previous || previous.depth < LAYERED.maxDepth) {
        previous = { drawn: current, depth: (previous?.depth ?? 0) + 1 };
      }
      placements.set(current, previous);
    }
  }
  const trees = new Map<string, FrameTree>();
  const roots: FrameTree[] = [];
  const sortFrames = (a: FrameTree, b: FrameTree) => {
    const ao = a.frame.order ?? Number.POSITIVE_INFINITY;
    const bo = b.frame.order ?? Number.POSITIVE_INFINITY;
    if (ao !== bo) return ao < bo ? -1 : 1;
    return frameIndex.get(a.frame.id)! - frameIndex.get(b.frame.id)!;
  };
  for (const id of inputs.keys()) {
    const { drawn, depth } = placements.get(id)!;
    if (drawn === id) trees.set(id, { frame: inputs.get(id)!, depth, children: [], items: [], edges: [] });
  }
  for (const tree of trees.values()) {
    if (tree.depth > 1) trees.get(tree.frame.parent!)!.children.push(tree);
    else roots.push(tree);
  }
  roots.sort(sortFrames);
  for (const tree of trees.values()) tree.children.sort(sortFrames);

  // Items: goal nodes are frame headers; everything else sits in its frame.
  const rootItems: LayoutNode[] = [];
  const rootEdges: LayoutEdge[] = [];
  const frameOf = new Map<string, FrameTree>();
  const headers = new Map<string, LayoutNode>();
  for (const node of nodes) {
    if (node.kind === "goal" && trees.has(node.id)) {
      headers.set(node.id, node);
      continue;
    }
    const frameId = node.frame !== undefined ? placements.get(node.frame)?.drawn : undefined;
    const tree = frameId !== undefined ? trees.get(frameId) : undefined;
    if (tree) {
      tree.items.push(node);
      frameOf.set(node.id, tree);
    } else rootItems.push(node);
  }
  // Cross-frame edges are routed after placement. Each block needs
  // only its own edges to decide which cards connect and which wrap.
  for (const edge of edges) {
    const frame = frameOf.get(edge.from);
    if (frame === frameOf.get(edge.to)) (frame?.edges ?? rootEdges).push(edge);
  }

  const boxes = new Map<string, VizNodeBox>();
  const placedFrames: PlacedFrame[] = [];
  /** Items hidden in a collapsed frame map to the frame's header node, if it has one. */
  const hiddenTo = new Map<string, string | null>();

  const countItems = (tree: FrameTree): number =>
    tree.items.length + tree.children.reduce((sum, child) => sum + countItems(child), 0);
  const hideAll = (tree: FrameTree, header: string | null) => {
    for (const item of tree.items) hiddenTo.set(item.id, header);
    for (const child of tree.children) {
      if (headers.has(child.frame.id)) hiddenTo.set(child.frame.id, header);
      hideAll(child, header);
    }
  };

  const measureFrame = (tree: FrameTree): FrameBox => {
    const minWidth = card.w + 2 * LAYERED.padX;
    if (tree.frame.collapsed) {
      hideAll(tree, headers.has(tree.frame.id) ? tree.frame.id : null);
      return {
        w: minWidth,
        h: header,
        place: (x, y, width) => {
          placedFrames.push({
            id: tree.frame.id,
            label: tree.frame.label,
            meta: tree.frame.meta,
            parent: tree.depth > 1 ? tree.frame.parent : undefined,
            depth: tree.depth,
            collapsed: true,
            x,
            y,
            w: width,
            h: header,
            header,
            itemCount: countItems(tree),
          });
        },
      };
    }
    const block = layoutBlock(tree.items, tree.edges, wrapWidthAt(tree.depth), clearSkips, scale);
    if (block.wrappedCards) layout.wrappedCards = (layout.wrappedCards ?? 0) + block.wrappedCards;
    const children = tree.children.map(measureFrame);
    const contentW = Math.max(block.w, ...children.map((child) => child.w), card.w);
    const childrenH = children.reduce((sum, child) => sum + child.h, 0) + Math.max(0, children.length - 1) * LAYERED.nestedGap;
    const gap = block.h > 0 && children.length > 0 ? LAYERED.nestedGap : 0;
    const contentH = block.h + gap + childrenH;
    const h = header + contentH + (contentH > 0 ? LAYERED.padBottom : 0);
    return {
      w: Math.max(minWidth, contentW + 2 * LAYERED.padX),
      h,
      place: (x, y, width, rowHeight = h) => {
        const innerX = x + LAYERED.padX;
        const innerW = width - 2 * LAYERED.padX;
        const top = y + header + (rowHeight - h) / 2;
        for (const [id, box] of block.centres) {
          boxes.set(id, { ...box, x: innerX + box.x, y: top + box.y });
        }
        let childY = top + block.h + gap;
        tree.children.forEach((_, index) => {
          children[index].place(innerX, childY, innerW);
          childY += children[index].h + LAYERED.nestedGap;
        });
        placedFrames.push({
          id: tree.frame.id,
          label: tree.frame.label,
          meta: tree.frame.meta,
          parent: tree.depth > 1 ? tree.frame.parent : undefined,
          depth: tree.depth,
          collapsed: false,
          x,
          y,
          w: width,
          h: rowHeight,
          header,
          itemCount: countItems(tree),
        });
      },
    };
  };

  const rootBlock = layoutBlock(rootItems, rootEdges, wrapWidthAt(0), clearSkips, scale);
  if (rootBlock.wrappedCards) layout.wrappedCards = rootBlock.wrappedCards;
  const measured = roots.map(measureFrame);
  // Frames fill the width the view gives them (items stay left-aligned in them).
  const width = Math.max(rootBlock.w, ...measured.map((frame) => frame.w), measured.length > 0 && options.width > 0 ? options.width : 0);
  let y = LAYERED.pad;
  for (const [id, box] of rootBlock.centres) {
    boxes.set(id, { ...box, x: LAYERED.pad + box.x, y: y + box.y });
  }
  if (rootBlock.h > 0) y += rootBlock.h + (measured.length > 0 ? LAYERED.frameGap : 0);
  // Pack short, consecutive goals without reordering them. Use the
  // pane width here, even if a long chain elsewhere is many screens wide.
  const gap = LAYERED.frameGap;
  const minWidth = LAYERED.maxLooseWidth / scale + 2 * LAYERED.padX;
  const columns = options.wrapSmallFrames ? Math.floor((options.width + gap) / (minWidth + gap)) : 1;
  const small = (i: number) => headers.has(roots[i].frame.id) && measured[i].w <= minWidth
    && (roots[i].frame.collapsed || (roots[i].children.length === 0 && roots[i].items.length <= (scale < 1 ? 3 : 1)));
  for (let first = 0; first < measured.length;) {
    let end = first + 1;
    if (columns > 1 && small(first)) {
      while (end < measured.length && small(end) && (measured[end].h === header) === (measured[first].h === header)) end++;
    }
    const count = Math.max(1, Math.min(columns, end - first));
    const cellW = count > 1 ? (options.width + gap) / count - gap : width;
    for (let start = first; start < end; start += count) {
      const stop = Math.min(end, start + count);
      let height = measured[start].h;
      for (let i = start + 1; i < stop; i++) height = Math.max(height, measured[i].h);
      for (let i = start; i < stop; i++) {
        measured[i].place(LAYERED.pad + (i - start) * (cellW + gap), y, cellW, height);
      }
      y += height + (stop < measured.length ? gap : 0);
    }
    first = end;
  }
  // Frames are pushed child first; draw parents first.
  placedFrames.sort((a, b) => a.depth - b.depth);

  // Goal headers: the frame's header strip is the goal's node.
  for (const frame of placedFrames) {
    const node = headers.get(frame.id);
    if (!node) continue;
    boxes.set(node.id, { id: node.id, x: frame.x + frame.w / 2, y: frame.y + frame.header / 2, w: frame.w, h: frame.header });
  }

  // Routes: an end hidden in a collapsed frame goes to its header.
  const routes = new Map<string, EdgeRoute>();
  const seen = new Set<string>();
  for (const edge of edges) {
    const from = hiddenTo.has(edge.from) ? hiddenTo.get(edge.from) : edge.from;
    const to = hiddenTo.has(edge.to) ? hiddenTo.get(edge.to) : edge.to;
    if (!from || !to || from === to) continue;
    const a = boxes.get(from);
    const b = boxes.get(to);
    if (!a || !b) continue;
    const key = `${edge.relation}\u0000${from}\u0000${to}`;
    if (from !== edge.from || to !== edge.to) {
      if (seen.has(key)) continue;
      seen.add(key);
    }
    routes.set(edge.id, routeBetween(a, b));
  }

  layout.nodes = boxes;
  layout.frames = placedFrames;
  layout.routes = routes;
  // The picture itself: the view adds its own padding around it.
  layout.bounds = { x: LAYERED.pad, y: LAYERED.pad, w: width, h: y - LAYERED.pad };
  return layout;
}
