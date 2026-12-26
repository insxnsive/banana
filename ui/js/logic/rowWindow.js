/* A long song table keeps only the rows near the window in the page. The rows come in blocks, each a <tbody> of its own, and
   the space of the blocks that are not drawn is a gap above the next one (listRows.js draws them, tracks.css has the gap).
   This holds what each list knows of its rows, so select all, moving, removing and jumping work on every row, and where each
   list was, so a redraw and Back find the same rows. No DOM here. */
export const LONG = 60, BLOCK = 10;
// The first drawing fills a tall window. listRows.js adds what is still missing before the page is painted.
const FIRST = 3;
let places = new Map();
const lists = new Map();

/* One long table. `html(from, to)` returns the rows of a range, `row(i)` the data attributes of one row, `label(i)` its title
   and artist as they are written in it and `off(i)` whether it can't play, for rows whose attributes don't say so. `height`
   is a row's height in CSS pixels. */
export class RowList {
 constructor(ctx, key, spec) {
  Object.assign(this, {ctx, key});
  this.fill(spec);
  const was = places.get(key);
  // Blocks with a taller row (a note under the title) keep the height they were drawn at.
  this.tall = new Map([...was?.tall || []].filter(([b]) => b < this.blocks));
  const kept = (was?.drawn || []).filter(b => b < this.blocks);
  this.drawn = kept.length ? kept : Array.from({length: Math.min(FIRST, this.blocks)}, (_, b) => b);
 }
 /* Takes what the table lists now: all of it at first, and again when more rows came after its end. */
 fill({total, height, html, row, label, off = () => false}) {
  Object.assign(this, {total, height, html, row, label, off, all: null, names: null, blocks: Math.ceil(total / BLOCK)});
 }
 blockHtml(b) { return '<tbody data-block="' + b + '">' + this.html(b * BLOCK, Math.min(this.total, (b + 1) * BLOCK)) + '</tbody>'; }
 rowsOf(b) { return Math.min(this.total, (b + 1) * BLOCK) - b * BLOCK; }
 /* Where block `b` starts, from the top of the first row. */
 top(b) {
  let y = Math.min(this.total, b * BLOCK) * this.height;
  for (const [t, extra] of this.tall) if (t < b) y += extra;
  return y;
 }
 rowTop(i) { return this.top(Math.floor(i / BLOCK)) + (i % BLOCK) * this.height; }
 /* The block at the height `y`, the first or last one outside the list. */
 blockAt(y) {
  let lo = 0, hi = this.blocks - 1;
  while (lo < hi) { const mid = (lo + hi + 1) >> 1; if (this.top(mid) <= y) lo = mid; else hi = mid - 1; }
  return lo;
 }
 /* The height a block was drawn at. True when it is news. */
 measured(b, px) {
  const extra = px - this.rowsOf(b) * this.height, was = this.tall.get(b) || 0;
  if (Math.abs(extra - was) < 1) return false;
  if (Math.abs(extra) < 1) this.tall.delete(b); else this.tall.set(b, extra);
  return true;
 }
 /* The blocks to have in the page for a window from `y0` to `y1`: all within `ahead` pixels of it, the drawn ones within
    `keep` more, and those of the rows in `pinned`, wherever they are. */
 near(y0, y1, ahead, keep, pinned = []) {
  const want = new Set();
  for (let b = this.blockAt(y0 - ahead), last = this.blockAt(y1 + ahead); b <= last; b++) want.add(b);
  const from = this.blockAt(y0 - ahead - keep), to = this.blockAt(y1 + ahead + keep);
  for (const b of this.drawn) if (b >= from && b <= to) want.add(b);
  for (const b of this.around(pinned)) want.add(b);
  return [...want].sort((a, b) => a - b);
 }
 /* The blocks of these rows and of the ones right next to them, so Tab finds its way from a row that is out of sight. */
 around(rows) { return rows.flatMap(i => [i - 2, i, i + 2]).filter(i => i >= 0 && i < this.total).map(i => Math.floor(i / BLOCK)); }
 setDrawn(blocks) { this.drawn = blocks; places.set(this.key, {drawn: blocks, tall: new Map(this.tall)}); }
 /* Every row of the list, drawn or not, with the data attributes its element has. */
 get rows() { return this.all ||= Array.from({length: this.total}, (_, i) => ({list: this, i, dataset: this.row(i), off: this.off(i)})); }
 get labels() { return this.names ||= Array.from({length: this.total}, (_, i) => this.label(i)); }
}

/* Called when a table is drawn. Null for a short list, which has all its rows in the page. */
export function holdRows(ctx, key, spec) {
 if (spec.total <= LONG) { lists.delete(ctx); return null; }
 const list = new RowList(ctx, key, spec);
 lists.set(ctx, list);
 return list;
}
/* The page shows only these long tables now. The others are let go: a page that comes back lists its songs again. */
export function keepLists(names) { for (const name of [...lists.keys()]) if (!names.includes(name)) lists.delete(name); }
/* The list of a table: by the name in its data-long, or by its context. */
export const listOf = table => table?.dataset?.long === undefined ? null : lists.get(table.dataset.long || table.dataset.ctx) || null;

/* ---------- Rows, drawn or not ----------
   Code that works on a whole table takes these: the row elements of a short table, the entries of `rows` of a long one. */
export const tableRows = table => listOf(table)?.rows || (typeof table?.querySelectorAll === 'function' ? [...table.querySelectorAll('tbody tr')] : []);
/* The entry that stands for a row element among them. */
export const rowEntry = el => listOf(el?.closest?.('.tt'))?.rows[+el.dataset.i] || el;
/* The other way round: the element of an entry, drawn now if it was not in the page. */
let drawRow = () => null;
export const setRowDrawer = fn => { drawRow = fn; };
export const rowElement = row => row?.list ? drawRow(row) : row;

export const forgetRows = key => { places.delete(key); };
/* Each page in Back and Forward keeps its own places, so going back finds the row it left. */
export const rowDepths = () => new Map(places);
export function useRowDepths(saved) { places = new Map(saved); }
