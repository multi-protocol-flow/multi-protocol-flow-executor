/**
 * 工作区切换入口：先检查未保存的流程修改，再执行切换。
 */

import { toast } from 'sonner';
import { getLL } from '@/i18n/i18n-lazy';
import { useFlowStore, useUIStore, useWorkspaceStore } from '@/stores';

async function runWorkspaceSwitch(id: string): Promise<void> {
  const ll = getLL();
  try {
    await useWorkspaceStore.getState().switchWorkspace(id);
  } catch (error) {
    toast.error(ll.settings.workspace_switch_failed(), {
      description: error instanceof Error ? error.message : String(error),
    });
  }
}

/** 请求切换到指定工作区；存在未保存流程时先确认 */
export function requestWorkspaceSwitch(id: string): void {
  const ll = getLL();
  const dirtyTabs = useFlowStore.getState().tabs.filter((tab) => tab.isDirty);
  if (dirtyTabs.length > 0) {
    useUIStore.getState().showConfirm({
      title: ll.settings.workspace_dirty_title(),
      description: ll.settings
        .workspace_dirty_desc(dirtyTabs.map((tab) => `"${tab.name}"`).join(', ')),
      confirmText: ll.settings.workspace_discard_and_switch(),
      onConfirm: () => runWorkspaceSwitch(id),
    });
    return;
  }
  void runWorkspaceSwitch(id);
}
