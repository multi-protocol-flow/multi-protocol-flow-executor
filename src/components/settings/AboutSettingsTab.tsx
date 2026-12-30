import { useEffect, useState } from 'react';
import ReactMarkdown from 'react-markdown';
import remarkGfm from 'remark-gfm';
import {
  RefreshCw,
  Sparkles,
  CheckCircle2,
  AlertCircle,
  ExternalLink,
  Globe,
  FileText,
  BookOpen,
  Cpu,
  Download,
  Loader2,
  Calendar,
  ChevronDown,
  ChevronUp,
} from 'lucide-react';
import { Button } from '@/components/ui/button';
import { Badge } from '@/components/ui/badge';
import { Switch } from '@/components/ui/switch';
import { Progress } from '@/components/ui/progress';
import { ScrollArea } from '@/components/ui/scroll-area';
import { useUpdateStore } from '@/stores/update';
import { useSettingsStore } from '@/stores/settings';
import { getLL } from '@/i18n/i18n-lazy';
import { cn } from '@/lib/utils';
async function openExternalUrl(url: string) {
  try {
    const { openUrl } = await import('@tauri-apps/plugin-opener');
    await openUrl(url);
  } catch {
    window.open(url, '_blank');
  }
}

function formatBytes(bytes?: number | null): string {
  if (bytes == null || isNaN(bytes)) return '-- MB';
  const mb = bytes / (1024 * 1024);
  return `${mb.toFixed(1)} MB`;
}

function formatSpeed(bytesPerSec?: number): string {
  if (!bytesPerSec || bytesPerSec <= 0) return '-- MB/s';
  const mbps = bytesPerSec / (1024 * 1024);
  return `${mbps.toFixed(2)} MB/s`;
}
function hasMeaningfulNotes(notes?: string | null): boolean {
  if (!notes) return false;
  const trimmed = notes.trim();
  if (!trimmed) return false;
  // 忽略形如 "Release v0.3.0-beta.1" 的默认占位内容
  if (/^Release\s+v?[\w.-]+$/i.test(trimmed)) return false;
  return true;
}

export function AboutSettingsTab() {
  const ll = getLL();
  const currentVersion = useUpdateStore((s) => s.currentVersion);
  const status = useUpdateStore((s) => s.status);
  const updateInfo = useUpdateStore((s) => s.updateInfo);
  const progress = useUpdateStore((s) => s.progress);
  const error = useUpdateStore((s) => s.error);
  const loadCurrentVersion = useUpdateStore((s) => s.loadCurrentVersion);
  const checkForUpdates = useUpdateStore((s) => s.checkForUpdates);
  const startDownload = useUpdateStore((s) => s.startDownload);
  const installAndRestart = useUpdateStore((s) => s.installAndRestart);
  const ignoreCurrentVersion = useUpdateStore((s) => s.ignoreCurrentVersion);

  const [showChangelog, setShowChangelog] = useState(false);

  const autoCheckUpdate = useSettingsStore((s) => s.autoCheckUpdate);
  const includePrerelease = useSettingsStore((s) => s.includePrerelease);
  const setAutoCheckUpdate = useSettingsStore((s) => s.setAutoCheckUpdate);
  const setIncludePrerelease = useSettingsStore((s) => s.setIncludePrerelease);

  useEffect(() => {
    void loadCurrentVersion();
  }, [loadCurrentVersion]);

  const isChecking = status === 'checking';
  const isDownloading = status === 'downloading';
  const isDownloaded = status === 'downloaded';
  const isError = status === 'error';
  const hasUpdate = updateInfo?.hasUpdate;
  const hasNotes = hasMeaningfulNotes(updateInfo?.releaseNotes);

  return (
    <div className="space-y-4 sm:space-y-5 select-none">
      {/* 软件标识与版本头图卡片 */}
      <div className="rounded-xl border border-border/70 bg-muted/20 p-4 sm:p-5">
        <div className="flex flex-col sm:flex-row sm:items-center justify-between gap-3 sm:gap-4">
          <div className="flex items-center gap-3 sm:gap-4 min-w-0 flex-1">
            <div className="h-12 w-12 sm:h-14 sm:w-14 rounded-xl bg-background border border-border/80 flex items-center justify-center p-2 shadow-2xs shrink-0">
              <img src="/mpe-logo.svg" alt="MPE Flow Logo" className="h-full w-full object-contain" />
            </div>
            <div className="min-w-0 flex-1">
              <div className="flex items-center gap-2 flex-wrap">
                <h3 className="text-sm sm:text-base font-bold text-foreground truncate">{ll.settings.app_name()}</h3>
                <Badge variant="outline" className="text-[11px] sm:text-xs font-mono font-normal shrink-0">
                  v{currentVersion || '0.1.1-beta.2'}
                </Badge>
              </div>
              <p className="text-[11px] sm:text-xs text-muted-foreground mt-0.5 line-clamp-1">
                {ll.settings.app_subtitle()}
              </p>
            </div>
          </div>

          <div className="shrink-0 flex items-center gap-2 self-start sm:self-center">
            <Button
              variant="outline"
              size="sm"
              className="text-xs h-8 gap-1.5 cursor-pointer shrink-0"
              onClick={() => checkForUpdates(true)}
              disabled={isChecking}
            >
              <RefreshCw className={`h-3.5 w-3.5 ${isChecking ? 'animate-spin text-primary' : ''}`} />
              <span>{isChecking ? ll.settings.checking_updates() : ll.settings.check_updates()}</span>
            </Button>
          </div>
        </div>

        {/* 状态指示条（非更新可用状态时显示） */}
        {!hasUpdate && (
          <div className="mt-3.5 pt-3 border-t border-border/50 flex items-center justify-between text-xs">
            {status === 'up-to-date' ? (
              <div className="flex items-center gap-1.5 text-emerald-600 dark:text-emerald-400">
                <CheckCircle2 className="h-4 w-4" />
                <span>{ll.settings.update_already_latest()}</span>
              </div>
            ) : status === 'error' ? (
              <div className="flex items-center gap-1.5 text-destructive">
                <AlertCircle className="h-4 w-4" />
                <span>{ll.settings.update_check_failed()}{error ? `: ${error}` : ''}</span>
              </div>
            ) : (
              <div className="text-muted-foreground">
                {ll.settings.version_current()}: v{currentVersion || '0.1.1-beta.2'}
              </div>
            )}
          </div>
        )}
      </div>

      {/* 发现新版本独立通知与操作卡片 */}
      {hasUpdate && updateInfo && (
        <div className="rounded-xl border border-amber-500/30 bg-gradient-to-b from-amber-500/[0.08] to-amber-500/[0.03] dark:from-amber-500/[0.12] dark:to-amber-500/[0.04] p-4 sm:p-5 shadow-xs space-y-3.5">
          {/* 头部：新版本标识与元信息 */}
          <div className="space-y-1.5">
            <div className="flex items-center justify-between gap-2 flex-wrap">
              <div className="flex items-center gap-2.5 min-w-0">
                <div className="h-8 w-8 rounded-lg bg-amber-500/15 border border-amber-500/25 flex items-center justify-center shrink-0 text-amber-600 dark:text-amber-400">
                  <Sparkles className="h-4 w-4" />
                </div>
                <div className="flex items-center gap-2 flex-wrap text-xs">
                  <span className="font-semibold text-foreground">
                    {ll.settings.update_available()}:
                  </span>
                  <span className="font-mono font-bold text-amber-600 dark:text-amber-400 text-xs sm:text-sm">
                    v{updateInfo.latestVersion}
                  </span>
                  {updateInfo.isPrerelease && (
                    <Badge variant="secondary" className="text-[10px] px-1.5 py-0 text-amber-600 bg-amber-500/10 border-amber-500/20">
                      Pre-release
                     </Badge>
                  )}
                </div>
              </div>

              {updateInfo.releaseDate && (
                <span className="flex items-center gap-1 text-[11px] text-muted-foreground font-normal shrink-0">
                  <Calendar className="h-3 w-3" />
                  {new Date(updateInfo.releaseDate).toLocaleDateString()}
                </span>
              )}
            </div>

            {currentVersion && (
              <div className="text-[11px] text-muted-foreground font-normal pl-10.5">
                <span className="font-mono bg-background/60 border border-border/50 px-1.5 py-0.5 rounded">
                  v{currentVersion} → v{updateInfo.latestVersion}
                </span>
              </div>
            )}
          </div>

          {/* 下载进度条 */}
          {isDownloading && (
            <div className="rounded-lg border border-border/60 bg-background/80 p-3 space-y-2">
              <div className="flex items-center justify-between text-xs">
                <span className="font-medium text-foreground flex items-center gap-1.5">
                  <Loader2 className="h-3.5 w-3.5 animate-spin text-amber-600 dark:text-amber-400" />
                  {ll.settings.downloading_update()}
                </span>
                <span className="font-mono font-semibold text-foreground">
                  {progress ? `${Math.round(progress.percent)}%` : '0%'}
                </span>
              </div>
              <Progress value={progress?.percent ?? 0} className="h-2" />
              <div className="flex items-center justify-between text-[11px] text-muted-foreground font-mono">
                <span>
                  {formatBytes(progress?.received)} / {formatBytes(progress?.total)}
                </span>
                <span>{formatSpeed(progress?.bytesPerSec)}</span>
              </div>
            </div>
          )}

          {/* 下载完成提示 */}
          {isDownloaded && (
            <div className="flex items-center gap-2 rounded-lg border border-emerald-500/25 bg-emerald-500/10 p-3 text-xs text-emerald-700 dark:text-emerald-300">
              <CheckCircle2 className="h-4 w-4 shrink-0 text-emerald-600 dark:text-emerald-400" />
              <span className="font-medium">{ll.settings.download_completed()}</span>
            </div>
          )}

          {/* 错误提示 */}
          {isError && (
            <div className="flex items-start gap-2.5 rounded-lg border border-destructive/25 bg-destructive/10 p-3 text-xs text-destructive">
              <AlertCircle className="h-4 w-4 shrink-0 mt-0.5" />
              <div className="space-y-1 flex-1 min-w-0">
                <div className="font-medium">{ll.settings.update_check_failed()}</div>
                {error && <div className="text-[11px] opacity-90 break-words">{error}</div>}
              </div>
              <Button
                variant="outline"
                size="sm"
                className="h-7 text-xs px-2.5 shrink-0"
                onClick={startDownload}
              >
                {ll.settings.retry_update()}
              </Button>
            </div>
          )}

          {/* 操作控制栏 */}
          <div className="flex flex-wrap items-center justify-between gap-2.5 pt-2 border-t border-amber-500/20">
            {/* 次要操作按钮组 */}
            <div className="flex items-center gap-1.5 flex-wrap">
              {hasNotes && (
                <Button
                  variant="outline"
                  size="sm"
                  className="h-8 text-xs px-2.5 bg-background/70 hover:bg-background border-border/70 gap-1.5 cursor-pointer shrink-0"
                  onClick={() => setShowChangelog((prev) => !prev)}
                >
                  {showChangelog ? (
                    <>
                      <ChevronUp className="h-3.5 w-3.5" />
                      <span>{ll.settings.hide_changelog()}</span>
                    </>
                  ) : (
                    <>
                      <ChevronDown className="h-3.5 w-3.5" />
                      <span>{ll.settings.view_changelog()}</span>
                    </>
                  )}
                </Button>
              )}

              {updateInfo.downloadUrl && !isDownloading && !isDownloaded && (
                <Button
                  variant="ghost"
                  size="sm"
                  className="h-8 text-xs px-2.5 text-muted-foreground hover:text-foreground gap-1.5 cursor-pointer shrink-0"
                  onClick={() => openExternalUrl(updateInfo.downloadUrl!)}
                  title={ll.settings.open_in_browser()}
                >
                  <ExternalLink className="h-3.5 w-3.5" />
                  <span>{ll.settings.open_in_browser()}</span>
                </Button>
              )}

              {!isDownloading && !isDownloaded && (
                <Button
                  variant="ghost"
                  size="sm"
                  className="h-8 text-xs px-2.5 text-muted-foreground hover:text-foreground cursor-pointer shrink-0"
                  onClick={ignoreCurrentVersion}
                >
                  {ll.settings.skip_version()}
                </Button>
              )}
            </div>

            {/* 主要操作按钮 */}
            <div className="shrink-0 flex items-center ml-auto">
              {isDownloaded ? (
                <Button
                  variant="default"
                  size="sm"
                  className="h-8 text-xs px-4 bg-emerald-600 hover:bg-emerald-700 text-white gap-1.5 cursor-pointer shadow-xs font-medium shrink-0"
                  onClick={installAndRestart}
                >
                  <CheckCircle2 className="h-3.5 w-3.5" />
                  <span>{ll.settings.install_and_restart()}</span>
                </Button>
              ) : isDownloading ? (
                <Button variant="default" size="sm" className="h-8 text-xs px-4 gap-1.5 shrink-0" disabled>
                  <Loader2 className="h-3.5 w-3.5 animate-spin" />
                  <span>{ll.settings.downloading_update()}</span>
                </Button>
              ) : (
                <Button
                  variant="default"
                  size="sm"
                  className="h-8 text-xs px-4 bg-amber-600 hover:bg-amber-700 text-white gap-1.5 cursor-pointer shadow-xs font-medium shrink-0"
                  onClick={startDownload}
                >
                  <Download className="h-3.5 w-3.5" />
                  <span>{ll.settings.download_update()}</span>
                </Button>
              )}
            </div>
          </div>

          {/* 更新日志展开区域（使用 Radix ScrollArea 原生支持触控板与滚轮流畅滚动） */}
          {showChangelog && hasNotes && updateInfo.releaseNotes && (
            <div className="rounded-lg border border-border/80 bg-background/95 dark:bg-background/80 overflow-hidden shadow-xs">
              <div className="px-3.5 py-2 border-b border-border/50 bg-muted/30 flex items-center justify-between text-xs">
                <span className="font-semibold text-foreground flex items-center gap-1.5">
                  <FileText className="h-3.5 w-3.5 text-amber-500" />
                  {ll.settings.view_changelog()}
                </span>
                <span className="font-mono text-[11px] text-muted-foreground">v{updateInfo.latestVersion}</span>
              </div>
              <ScrollArea className="max-h-64 sm:max-h-80 w-full">
                <div className="p-3.5 sm:p-4 text-xs leading-relaxed select-text space-y-2">
                  <div className="prose prose-sm dark:prose-invert max-w-none text-xs leading-relaxed select-text break-words">
                    <ReactMarkdown remarkPlugins={[remarkGfm]}>
                      {updateInfo.releaseNotes}
                    </ReactMarkdown>
                  </div>
                </div>
              </ScrollArea>
            </div>
          )}
        </div>
      )}

      {/* 更新策略偏好卡片 */}
      <div className="space-y-3">
        <h4 className="text-xs font-semibold uppercase tracking-wider text-muted-foreground">
          {ll.settings.appearance()}
        </h4>

        <div className="rounded-xl border border-border/70 divide-y divide-border/50 bg-muted/10">
          <div className="p-3.5 sm:p-4 flex items-center justify-between gap-3 flex-wrap sm:flex-nowrap">
            <div className="space-y-0.5 min-w-0 flex-1 pr-2">
              <div className="text-xs font-medium text-foreground">
                {ll.settings.auto_check_updates()}
              </div>
              <div className="text-[11px] text-muted-foreground leading-relaxed">
                {ll.settings.auto_check_updates_desc()}
              </div>
            </div>
            <div
              role="switch"
              aria-checked={autoCheckUpdate}
              aria-label={ll.settings.auto_check_updates()}
              tabIndex={0}
              onClick={() => void setAutoCheckUpdate?.(!autoCheckUpdate)}
              onKeyDown={(e) => {
                if (e.key === 'Enter' || e.key === ' ') {
                  e.preventDefault();
                  void setAutoCheckUpdate?.(!autoCheckUpdate);
                }
              }}
              className={cn(
                'flex items-center gap-1.5 h-7 px-2 rounded-md border transition-colors cursor-pointer select-none shrink-0 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-offset-1',
                autoCheckUpdate
                  ? 'bg-emerald-500/10 border-emerald-500/35 text-emerald-600 dark:bg-emerald-950/40 dark:border-emerald-600/40 dark:text-emerald-300'
                  : 'bg-muted/40 border-border/80 text-muted-foreground hover:bg-muted/60 dark:bg-zinc-900/60 dark:border-zinc-800 hover:text-foreground'
              )}
              title={autoCheckUpdate ? ll.settings.switch_enabled() : ll.settings.switch_disabled()}
            >
              <RefreshCw
                className={cn(
                  'h-3.5 w-3.5 shrink-0 transition-transform',
                  autoCheckUpdate
                    ? 'text-emerald-600 dark:text-emerald-400 scale-105'
                    : 'text-muted-foreground/70'
                )}
              />
              <span tabIndex={-1} aria-hidden="true" className="pointer-events-none inline-flex">
                <Switch
                  checked={autoCheckUpdate}
                  onCheckedChange={(checked) => void setAutoCheckUpdate?.(checked)}
                  variant="emerald"
                  className="scale-75 origin-center"
                  tabIndex={-1}
                />
              </span>
            </div>
          </div>

          <div className="p-3.5 sm:p-4 flex items-center justify-between gap-3 flex-wrap sm:flex-nowrap">
            <div className="space-y-0.5 min-w-0 flex-1 pr-2">
              <div className="text-xs font-medium text-foreground">
                {ll.settings.include_prerelease()}
              </div>
              <div className="text-[11px] text-muted-foreground leading-relaxed">
                {ll.settings.include_prerelease_desc()}
              </div>
            </div>
            <div
              role="switch"
              aria-checked={includePrerelease}
              aria-label={ll.settings.include_prerelease()}
              tabIndex={0}
              onClick={() => void setIncludePrerelease?.(!includePrerelease)}
              onKeyDown={(e) => {
                if (e.key === 'Enter' || e.key === ' ') {
                  e.preventDefault();
                  void setIncludePrerelease?.(!includePrerelease);
                }
              }}
              className={cn(
                'flex items-center gap-1.5 h-7 px-2 rounded-md border transition-colors cursor-pointer select-none shrink-0 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-offset-1',
                includePrerelease
                  ? 'bg-emerald-500/10 border-emerald-500/35 text-emerald-600 dark:bg-emerald-950/40 dark:border-emerald-600/40 dark:text-emerald-300'
                  : 'bg-muted/40 border-border/80 text-muted-foreground hover:bg-muted/60 dark:bg-zinc-900/60 dark:border-zinc-800 hover:text-foreground'
              )}
              title={includePrerelease ? ll.settings.switch_enabled() : ll.settings.switch_disabled()}
            >
              <Sparkles
                className={cn(
                  'h-3.5 w-3.5 shrink-0 transition-transform',
                  includePrerelease
                    ? 'fill-emerald-500 text-emerald-500 dark:fill-emerald-400 dark:text-emerald-400 scale-105'
                    : 'text-muted-foreground/70'
                )}
              />
              <span tabIndex={-1} aria-hidden="true" className="pointer-events-none inline-flex">
                <Switch
                  checked={includePrerelease}
                  onCheckedChange={(checked) => void setIncludePrerelease?.(checked)}
                  variant="emerald"
                  className="scale-75 origin-center"
                  tabIndex={-1}
                />
              </span>
            </div>
          </div>
        </div>
      </div>

      {/* 运行时环境信息 */}
      <div className="space-y-2.5">
        <h4 className="text-xs font-semibold uppercase tracking-wider text-muted-foreground flex items-center gap-1.5">
          <Cpu className="h-3.5 w-3.5" />
          <span>{ll.settings.system_platform()}</span>
        </h4>

        <div className="rounded-xl border border-border/70 p-3.5 sm:p-4 bg-muted/10 grid grid-cols-1 sm:grid-cols-2 md:grid-cols-3 gap-3 text-xs">
          <div className="min-w-0">
            <div className="text-[11px] text-muted-foreground">Architecture</div>
            <div className="font-medium font-mono text-foreground mt-0.5 truncate">Tauri 2.x + Rust</div>
          </div>
          <div className="min-w-0">
            <div className="text-[11px] text-muted-foreground">Frontend</div>
            <div className="font-medium font-mono text-foreground mt-0.5 truncate">React 19 + TypeScript</div>
          </div>
          <div className="min-w-0">
            <div className="text-[11px] text-muted-foreground">Protocol Crates</div>
            <div className="font-medium font-mono text-foreground mt-0.5 truncate">7 Native + Sidecar Plugins</div>
          </div>
        </div>
      </div>

      {/* 社区与官方资源卡片 */}
      <div className="space-y-2.5">
        <h4 className="text-xs font-semibold uppercase tracking-wider text-muted-foreground">
          {ll.settings.official_website()}
        </h4>

        <div className="grid grid-cols-1 md:grid-cols-2 gap-2.5">
          <button
            type="button"
            onClick={() => openExternalUrl('https://mpe.run')}
            className="flex items-center justify-between p-3 rounded-lg border border-border/60 bg-muted/20 hover:bg-muted/50 transition-colors text-left group cursor-pointer gap-2 min-w-0"
          >
            <div className="flex items-center gap-2.5 min-w-0 flex-1">
              <Globe className="h-4 w-4 text-primary shrink-0" />
              <div className="min-w-0 flex-1">
                <div className="text-xs font-medium text-foreground truncate">{ll.settings.official_website()}</div>
                <div className="text-[11px] text-muted-foreground font-mono truncate">https://mpe.run</div>
              </div>
            </div>
            <ExternalLink className="h-3.5 w-3.5 text-muted-foreground group-hover:text-foreground transition-colors shrink-0" />
          </button>

          <button
            type="button"
            onClick={() => openExternalUrl('https://mpe.run/changelog')}
            className="flex items-center justify-between p-3 rounded-lg border border-border/60 bg-muted/20 hover:bg-muted/50 transition-colors text-left group cursor-pointer gap-2 min-w-0"
          >
            <div className="flex items-center gap-2.5 min-w-0 flex-1">
              <FileText className="h-4 w-4 text-primary shrink-0" />
              <div className="min-w-0 flex-1">
                <div className="text-xs font-medium text-foreground truncate">{ll.settings.view_changelog()}</div>
                <div className="text-[11px] text-muted-foreground font-mono truncate">https://mpe.run/changelog</div>
              </div>
            </div>
            <ExternalLink className="h-3.5 w-3.5 text-muted-foreground group-hover:text-foreground transition-colors shrink-0" />
          </button>

          <button
            type="button"
            onClick={() => openExternalUrl('https://mpe.run/docs')}
            className="flex items-center justify-between p-3 rounded-lg border border-border/60 bg-muted/20 hover:bg-muted/50 transition-colors text-left group cursor-pointer gap-2 min-w-0"
          >
            <div className="flex items-center gap-2.5 min-w-0 flex-1">
              <BookOpen className="h-4 w-4 text-primary shrink-0" />
              <div className="min-w-0 flex-1">
                <div className="text-xs font-medium text-foreground truncate">Documentation</div>
                <div className="text-[11px] text-muted-foreground font-mono truncate">https://mpe.run/docs</div>
              </div>
            </div>
            <ExternalLink className="h-3.5 w-3.5 text-muted-foreground group-hover:text-foreground transition-colors shrink-0" />
          </button>

          <button
            type="button"
            onClick={() => openExternalUrl('https://github.com/multi-protocol-flow-executor')}
            className="flex items-center justify-between p-3 rounded-lg border border-border/60 bg-muted/20 hover:bg-muted/50 transition-colors text-left group cursor-pointer gap-2 min-w-0"
          >
            <div className="flex items-center gap-2.5 min-w-0 flex-1">
              <svg
                className="h-4 w-4 text-primary shrink-0"
                viewBox="0 0 24 24"
                fill="none"
                stroke="currentColor"
                strokeWidth={2}
                strokeLinecap="round"
                strokeLinejoin="round"
                aria-hidden="true"
              >
                <path d="M15 22v-4a4.8 4.8 0 0 0-1-3.5c3 0 6-2 6-5.5.08-1.25-.27-2.48-1-3.5.28-1.15.28-2.35 0-3.5 0 0-1 0-3 1.5-2.64-.5-5.36-.5-8 0C6 2 5 2 5 2c-.3 1.15-.3 2.35 0 3.5A5.403 5.403 0 0 0 4 9c0 3.5 3 5.5 6 5.5-.39.49-.68 1.05-.85 1.65-.17.6-.22 1.23-.15 1.85v4" />
                <path d="M9 18c-4.51 2-5-2-7-2" />
              </svg>
              <div className="min-w-0 flex-1">
                <div className="text-xs font-medium text-foreground truncate">{ll.settings.open_source_repo()}</div>
                <div className="text-[11px] text-muted-foreground font-mono truncate">GitHub / MPE Flow</div>
              </div>
            </div>
            <ExternalLink className="h-3.5 w-3.5 text-muted-foreground group-hover:text-foreground transition-colors shrink-0" />
          </button>
        </div>
      </div>
    </div>
  );
}
