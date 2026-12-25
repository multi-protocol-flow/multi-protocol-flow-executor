/**
 * WorkspacesSection - 设置页工作区管理区
 */
import { useState } from 'react';
import { Plus, Trash2 } from 'lucide-react';
import { Button } from '@/components/ui/button';
import { Badge } from '@/components/ui/badge';
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from '@/components/ui/select';
import { getLL } from '@/i18n/i18n-lazy';
import { toast } from 'sonner';
import { useUIStore, useWorkspaceStore } from '@/stores';
import { requestWorkspaceSwitch } from '@/lib/workspaceSwitch';
import { NewWorkspaceDialog } from '@/components/dialogs/NewWorkspaceDialog';

export function WorkspacesSection() {
  const ll = getLL();
  const activeWorkspaceId = useWorkspaceStore((s) => s.activeWorkspaceId);
  const workspaces = useWorkspaceStore((s) => s.workspaces);
  const isSwitching = useWorkspaceStore((s) => s.isSwitching);
  const [dialogOpen, setDialogOpen] = useState(false);

  return (
    <div className="space-y-3">
      <div className="flex items-center justify-between gap-2">
        <h3 className="text-sm font-semibold text-foreground">{ll.settings.workspace_section_title()}</h3>
        <Button
          type="button"
          variant="outline"
          size="sm"
          onClick={() => setDialogOpen(true)}
          className="gap-1"
        >
          <Plus className="h-3.5 w-3.5" />
          {ll.settings.workspace_new()}
        </Button>
      </div>

      <div className="flex items-center gap-2">
        <span className="text-xs text-muted-foreground shrink-0">{ll.settings.workspace_current()}</span>
        <Select
          value={activeWorkspaceId}
          onValueChange={(id) => requestWorkspaceSwitch(id)}
          disabled={isSwitching}
        >
          <SelectTrigger className="h-8 text-xs flex-1">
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
      </div>

      {workspaces.length > 0 && (
        <div className="space-y-1.5">
          {workspaces.map((ws) => {
            const isActive = ws.id === activeWorkspaceId;
            return (
              <div
                key={ws.id}
                className="flex items-center justify-between gap-2 rounded-md border border-border/60 px-2.5 py-1.5"
              >
                <div className="min-w-0">
                  <div className="flex items-center gap-1.5">
                    <span className="text-xs font-medium truncate">{ws.name}</span>
                    {isActive && (
                      <Badge variant="outline" className="text-[10px] px-1.5 py-0 h-4 font-normal">
                        {ll.settings.workspace_active_badge()}
                      </Badge>
                    )}
                  </div>
                  <div className="text-[11px] text-muted-foreground truncate">{ws.flowsDir}</div>
                </div>
                {!isActive && (
                  <Button
                    type="button"
                    variant="ghost"
                    size="icon"
                    className="h-6 w-6 shrink-0 text-muted-foreground hover:text-destructive"
                    title={ll.settings.workspace_delete()}
                    onClick={() => {
                      useUIStore.getState().showConfirm({
                        title: ll.settings.workspace_delete_confirm_title(),
                        description: ll.settings.workspace_delete_confirm_desc(),
                        confirmText: ll.settings.workspace_delete(),
                        onConfirm: async () => {
                          try {
                            await useWorkspaceStore.getState().deleteWorkspace(ws.id);
                          } catch (error) {
                            toast.error(ll.settings.workspace_delete_failed(), {
                              description: error instanceof Error ? error.message : String(error),
                            });
                          }
                        },
                      });
                    }}
                  >
                    <Trash2 className="h-3.5 w-3.5" />
                  </Button>
                )}
              </div>
            );
          })}
        </div>
      )}

      <p className="text-xs text-muted-foreground">{ll.settings.workspace_paths_note()}</p>

      <NewWorkspaceDialog open={dialogOpen} onOpenChange={setDialogOpen} />
    </div>
  );
}
