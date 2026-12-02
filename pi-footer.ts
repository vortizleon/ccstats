/**
 * Claude Code-style footer for pi.
 *
 * Line 1 mirrors Claude Code's statusline:
 *   [model] context 12% | cache 5m warm, 3m20s left
 * Line 2 mirrors `ccstats --statusline`:
 *   context 45k · 12 model calls · new input 1.2k · cache write 82k · cache read 495k · output 5.9k · $0.31
 *
 * Numbers come from the current session branch (pi's own usage records). `ccstats --source pi`
 * reports the same sessions from the transcripts on disk.
 *
 * Install with `ccstats init pi`, which copies this file to ~/.pi/agent/extensions/ccstats-footer.ts.
 */

import type { AssistantMessage } from "@earendil-works/pi-ai";
import type { ExtensionAPI } from "@earendil-works/pi-coding-agent";
import { truncateToWidth, visibleWidth } from "@earendil-works/pi-tui";

const h = (n: number): string => {
	if (n >= 1e9) return `${(n / 1e9).toFixed(1)}B`;
	if (n >= 1e6) return `${(n / 1e6).toFixed(1)}M`;
	if (n >= 1e3) return `${(n / 1e3).toFixed(1)}k`;
	return String(Math.round(n));
};

export default function (pi: ExtensionAPI) {
	pi.on("session_start", async (_event, ctx) => {
		ctx.ui.setFooter((tui, theme) => {
			// Refresh once a second so the cache countdown moves.
			const timer = setInterval(() => tui.requestRender(), 1000);

			return {
				dispose() {
					clearInterval(timer);
				},
				invalidate() {},
				render(width: number): string[] {
					const sep = theme.fg("dim", " · ");
					const bar = theme.fg("dim", " | ");

					// ---- session totals and last call (from pi's usage records)
					let input = 0, output = 0, cacheRead = 0, cacheWrite = 0, cost = 0, calls = 0;
					let last: AssistantMessage | undefined;
					let lastTs = 0;
					for (const e of ctx.sessionManager.getBranch()) {
						if (e.type !== "message" || e.message.role !== "assistant") continue;
						const m = e.message as AssistantMessage;
						calls++;
						input += m.usage.input;
						output += m.usage.output;
						cacheRead += m.usage.cacheRead;
						cacheWrite += m.usage.cacheWrite;
						cost += m.usage.cost.total;
						last = m;
						lastTs = typeof m.timestamp === "number" ? m.timestamp : Date.parse(String(m.timestamp)) || lastTs;
					}

					// ---- line 1: model, context %, cache state
					const usage = ctx.getContextUsage();
					const pct = usage?.percent != null ? Math.round(usage.percent) : null;
					const modelName = ctx.model?.id ?? "no-model";
					const ctxPct = pct == null ? "?" : `${pct}%`;
					const ctxColour = pct != null && pct > 90 ? "error" : pct != null && pct > 70 ? "warning" : "accent";
					const line1Parts = [
						theme.fg("accent", `[${modelName}]`) + " " + theme.fg("dim", "context ") + theme.fg(ctxColour, ctxPct),
					];

					if (last) {
						const long = (process.env.PI_CACHE_RETENTION ?? "").toLowerCase() === "long";
						const ttl = long ? 3600 : 300;
						const left = Math.round((lastTs + ttl * 1000 - Date.now()) / 1000);
						const ttlLabel = long ? "1h" : "5m";
						line1Parts.push(
							left > 0
								? theme.fg("dim", `cache ${ttlLabel} warm, ${Math.floor(left / 60)}m${left % 60}s left`)
								: theme.fg("dim", `cache ${ttlLabel} cold`),
						);
					}
					const line1 = line1Parts.join(bar);

					// ---- line 2: ccstats-style usage row
					const lastCtx = last ? last.usage.input + last.usage.cacheRead + last.usage.cacheWrite : 0;
					const line2Parts = [
						theme.bold("context") + " " + h(lastCtx),
						`${calls} model calls`,
						`new input ${h(input)}`,
						`cache write ${h(cacheWrite)}`,
						`cache read ${h(cacheRead)}`,
						`output ${h(output)}`,
						theme.fg("success", theme.bold(`$${cost.toFixed(2)}`)),
					];
					const line2 = line2Parts.join(sep);

					return [truncateToWidth(line1, width, "…"), truncateToWidth(line2, width, "…")];
				},
			};
		});
	});
}
