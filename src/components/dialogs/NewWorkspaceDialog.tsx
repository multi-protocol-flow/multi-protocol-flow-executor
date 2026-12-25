/**
 * NewWorkspaceDialog - 新建工作区对话框
 */
import { useEffect, useState } from 'react';
import { FolderOpen } from 'lucide-react';
import {
  Dialog,
  DialogContent,
  DialogHeader,
  DialogTitle,
  DialogFooter,
} from '@/components/ui/dialog';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { isTauriEnv } from '@/lib/platform';
import { getLL } from '@/i18n/i18n-lazy';
import { toast } from 'sonner';
import { useWorkspaceStore } from '@/stores';
import { requestWorkspaceSwitch } from '@/lib/workspaceSwitch';

async function getSettingsService() {
  if (isTauriEnv()) {
    return import('@/services/tauri/settings');
  }
  return import('@/services/tauri/settings.mock');
}

interface NewWorkspaceDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
}

export function NewWorkspaceDialog({ open, onOpenChange }: NewWorkspaceDialogProps) {
  const ll = getLL();
  const [name, setName] = useState('');
  const [flowsDir, setFlowsDir] = useState('');
  const [environmentsDir, setEnvironmentsDir] = useState('');
  const [reportsDir, setReportsDir] = useState('');
  const [isSubmitting, setIsSubmitting] = useState(false);

  useEffect(() => {
    if (open) {
      setName('');
      setFlowsDir('');
      setEnvironmentsDir('');
      setReportsDir('');
      setIsSubmitting(false);
    }
  }, [open]);

  const pickDirectory = async (current: string, onPicked: (dir: string) => void) => {
    const service = await getSettingsService();
    const dir = await service.selectDirectory(current);
    if (dir) onPicked(dir);
  };

  const handleCreate = async () => {
    const trimmedName = name.trim();
    const trimmedFlows = flowsDir.trim();
    if (!trimmedName) {
      toast.error(ll.settings.workspace_name_required());
      return;
    }
    if (!trimmedFlows) {
      toast.error(ll.settings.workspace_flows_dir_required());
      return;
    }
    setIsSubmitting(true);
    try {
      const created = await useWorkspaceStore.getState().createWorkspace({
        name: trimmedName,
        flowsDir: trimmedFlows,
        environmentsDir: environmentsDir.trim() || undefined,
        reportsDir: reportsDir.trim() || undefined,
      });
      onOpenChange(false);
      requestWorkspaceSwitch(created.id);
    } catch (error) {
      toast.error(ll.settings.workspace_create_failed(), {
        description: error instanceof Error ? error.message : String(error),
      });
    } finally {
      setIsSubmitting(false);
    }
  };

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent>
        <DialogHeader>
          <DialogTitle>{ll.settings.workspace_create_title()}</DialogTitle>
        </DialogHeader>
        <div className="space-y-3 py-2">
          <p className="text-xs text-muted-foreground">{ll.settings.workspace_create_desc()}</p>
          <div className="space-y-1">
            <label className="text-xs font-medium" htmlFor="workspace-name">
              {ll.settings.workspace_name()}
            </label>
            <Input
              id="workspace-name"
              value={name}
              onChange={(e) => setName(e.target.value)}
              placeholder={ll.settings.workspace_name_placeholder()}
              autoFocus
            />
          </div>
          <div className="space-y-1">
            <label className="text-xs font-medium" htmlFor="workspace-flows-dir">
              {ll.settings.workspace_flows_dir()}
            </label>
            <div className="flex gap-2">
              <Input
                id="workspace-flows-dir"
                value={flowsDir}
                onChange={(e) => setFlowsDir(e.target.value)}
                placeholder={ll.settings.not_set()}
              />
              <Button
                type="button"
                variant="outline"
                size="icon"
                title={ll.settings.select_dir()}
                onClick={() => pickDirectory(flowsDir, setFlowsDir)}
              >
                <FolderOpen className="h-4 w-4" />
              </Button>
            </div>
          </div>
          <div className="space-y-1">
            <label className="text-xs font-medium" htmlFor="workspace-env-dir">
              {ll.settings.environments_dir()}
            </label>
            <div className="flex gap-2">
              <Input
                id="workspace-env-dir"
                value={environmentsDir}
                onChange={(e) => setEnvironmentsDir(e.target.value)}
                placeholder={ll.settings.environments_dir_placeholder(flowsDir.trim() || '')}
              />
              <Button
                type="button"
                variant="outline"
                size="icon"
                title={ll.settings.select_dir()}
                onClick={() => pickDirectory(environmentsDir, setEnvironmentsDir)}
              >
                <FolderOpen className="h-4 w-4" />
              </Button>
            </div>
          </div>
          <div className="space-y-1">
            <label className="text-xs font-medium" htmlFor="workspace-reports-dir">
              {ll.settings.reports_dir()}
            </label>
            <div className="flex gap-2">
              <Input
                id="workspace-reports-dir"
                value={reportsDir}
                onChange={(e) => setReportsDir(e.target.value)}
                placeholder={ll.settings.not_set()}
              />
              <Button
                type="button"
                variant="outline"
                size="icon"
                title={ll.settings.select_dir()}
                onClick={() => pickDirectory(reportsDir, setReportsDir)}
              >
                <FolderOpen className="h-4 w-4" />
              </Button>
            </div>
          </div>
        </div>
        <DialogFooter>
          <Button type="button" variant="outline" onClick={() => onOpenChange(false)} disabled={isSubmitting}>
            {ll.flow.cancel()}
          </Button>
          <Button type="button" onClick={() => void handleCreate()} disabled={isSubmitting}>
            {ll.settings.workspace_create()}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
