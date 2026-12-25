/**
 * WorkspaceSelector - 左侧栏顶部工作区切换器
 */
import { Loader2, Settings2 } from 'lucide-react';
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from '@/components/ui/select';
import { Button } from '@/components/ui/button';
import { useWorkspaceStore, useUIStore } from '@/stores';
import { requestWorkspaceSwitch } from '@/lib/workspaceSwitch';
import { getLL } from '@/i18n/i18n-lazy';

export function WorkspaceSelector() {
  const ll = getLL();
  const activeWorkspaceId = useWorkspaceStore((s) => s.activeWorkspaceId);
  const workspaces = useWorkspaceStore((s) => s.workspaces);
  const isSwitching = useWorkspaceStore((s) => s.isSwitching);

  if (workspaces.length === 0) return null;

  return (
    <div className="flex items-center gap-1 px-2 py-1.5 border-b border-border/60 bg-muted/20 shrink-0">
      <Select
        value={activeWorkspaceId}
        onValueChange={(id) => requestWorkspaceSwitch(id)}
        disabled={isSwitching}
      >
        <SelectTrigger className="h-7 text-xs flex-1 min-w-0" aria-label={ll.settings.workspace_current()}>
          <SelectValue placeholder={ll.settings.workspace_switch_placeholder()} />
        </SelectTrigger>
        <SelectContent>
          {workspaces.map((ws) => (
            <SelectItem key={ws.id} value={ws.id} className="text-xs">
              {ws.name}
            </SelectItem>
          ))}
        </SelectContent>
      </Select>
      {isSwitching && (
        <Loader2
          className="h-3.5 w-3.5 animate-spin text-muted-foreground shrink-0"
          aria-label={ll.settings.workspace_switch_in_progress()}
        />
      )}
      <Button
        type="button"
        variant="ghost"
        size="icon"
        className="h-6 w-6 shrink-0"
        title={ll.settings.workspace_manage()}
        onClick={() => useUIStore.getState().openSettingsDialog('storage')}
      >
        <Settings2 className="h-3.5 w-3.5" />
      </Button>
    </div>
  );
}
