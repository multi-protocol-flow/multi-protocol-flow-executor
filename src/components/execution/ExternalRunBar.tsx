/**
 * ExternalRunBar - 外部运行（CLI `mpe run` / MCP 工具执行）横幅
 *
 * 只读展示：来源、流程名/工具名、状态、节点进度、耗时、错误；
 * 关闭后不再展示该 run，画布节点高亮同步清除。
 */
import { X } from 'lucide-react';
import { getLL } from '@/i18n/i18n-lazy';
import { selectVisibleExternalRun, useExternalRunStore } from '@/stores/externalRun';
import { useFlowStore } from '@/stores/flow';
import { cn } from '@/lib/utils';
import type { ExternalRunStatus } from '@/types';

const STATUS_CLASS: Record<ExternalRunStatus, string> = {
  running: 'text-blue-600 dark:text-blue-400',
  success: 'text-emerald-600 dark:text-emerald-400',
  failed: 'text-red-600 dark:text-red-400',
  cancelled: 'text-amber-600 dark:text-amber-400',
};

export function ExternalRunBar() {
  const runs = useExternalRunStore((s) => s.runs);
  const order = useExternalRunStore((s) => s.order);
  const dismiss = useExternalRunStore((s) => s.dismiss);
  const flowUuid = useFlowStore((s) => s.flow?.uuid ?? null);

  const ll = getLL();
  const run = selectVisibleExternalRun(runs, order, flowUuid);
  if (!run) return null;

  const name = run.flowName ?? run.toolName ?? run.flowFile ?? run.runId;
  const statusText =
    run.status === 'running'
      ? ll.execution.external_run.running()
      : run.status === 'success'
        ? ll.execution.external_run.success()
        : run.status === 'failed'
          ? ll.execution.external_run.failed()
          : ll.execution.external_run.cancelled();

  return (
    <div
      data-testid="external-run-bar"
      role="status"
      className="flex items-center gap-1.5 px-3 h-8 shrink-0 border-b border-border bg-muted/40 text-xs"
    >
      <span className="inline-flex items-center px-1.5 py-0.5 rounded bg-primary/10 text-primary font-medium shrink-0">
        {run.source === 'cli'
          ? ll.execution.external_run.source_cli()
          : ll.execution.external_run.source_mcp()}
      </span>
      <span className="font-medium truncate">{name}</span>
      <span className={cn('shrink-0', STATUS_CLASS[run.status])}>{statusText}</span>
      {run.totalNodes === 0 ? null : (
        <span className="text-muted-foreground shrink-0">
          {ll.execution.external_run.progress({
            completed: run.completedNodes,
            total: run.totalNodes,
          })}
        </span>
      )}
      {run.durationMs == null ? null : (
        <span className="text-muted-foreground shrink-0">
          {ll.execution.external_run.duration({ ms: run.durationMs })}
        </span>
      )}
      {run.error ? (
        <span className="text-red-600 dark:text-red-400 truncate min-w-0">{run.error}</span>
      ) : null}
      <button
        type="button"
        onClick={() => dismiss(run.runId)}
        aria-label={ll.execution.external_run.dismiss()}
        title={ll.execution.external_run.dismiss()}
        className="ml-auto inline-flex items-center justify-center size-5 rounded hover:bg-accent text-muted-foreground shrink-0"
      >
        <X className="size-3.5" />
      </button>
    </div>
  );
}
