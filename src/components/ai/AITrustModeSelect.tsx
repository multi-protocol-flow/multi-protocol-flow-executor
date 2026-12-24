/**
 * AI 权限模式快捷选择器（请求批准 / 完全访问）
 * 位于输入框工具栏，以感叹号按钮呈现，点击展开模式选择菜单。
 */

import { useState, useRef, useEffect, memo } from 'react';
import { Check, ShieldAlert, ShieldCheck } from 'lucide-react';
import { useAIStore } from '@/stores/ai';
import { getLL } from '@/i18n/i18n-lazy';

export const AITrustModeSelect = memo(function AITrustModeSelect() {
  const ll = getLL();
  const alwaysTrustHighRisk = useAIStore((s) => s.alwaysTrustHighRisk);
  const setAlwaysTrustHighRisk = useAIStore((s) => s.setAlwaysTrustHighRisk);

  const [isOpen, setIsOpen] = useState(false);
  const containerRef = useRef<HTMLDivElement>(null);

  // 点击外部或按 Esc 收起菜单
  useEffect(() => {
    if (!isOpen) return;

    const handlePointerDown = (e: MouseEvent | TouchEvent) => {
      if (containerRef.current && !containerRef.current.contains(e.target as Node)) {
        setIsOpen(false);
      }
    };

    const handleKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        setIsOpen(false);
      }
    };

    window.addEventListener('mousedown', handlePointerDown);
    window.addEventListener('touchstart', handlePointerDown);
    window.addEventListener('keydown', handleKeyDown);

    return () => {
      window.removeEventListener('mousedown', handlePointerDown);
      window.removeEventListener('touchstart', handlePointerDown);
      window.removeEventListener('keydown', handleKeyDown);
    };
  }, [isOpen]);

  const handleSelect = (fullAccess: boolean) => {
    setAlwaysTrustHighRisk(fullAccess);
    setIsOpen(false);
  };

  return (
    <div className="relative inline-flex items-center shrink-0" ref={containerRef}>
      <button
        type="button"
        onClick={() => setIsOpen((prev) => !prev)}
        aria-haspopup="listbox"
        aria-expanded={isOpen}
        aria-label={ll.ai.copilot.permission_mode()}
        title={
          alwaysTrustHighRisk
            ? ll.ai.copilot.permission_full_access_tip()
            : ll.ai.copilot.permission_request_approval_tip()
        }
        className={`inline-flex h-6 w-6 items-center justify-center rounded-md transition-colors cursor-pointer select-none ${
          alwaysTrustHighRisk
            ? 'text-amber-600 dark:text-amber-400 hover:bg-amber-500/10'
            : isOpen
              ? 'bg-muted text-foreground'
              : 'text-muted-foreground hover:bg-muted/70 hover:text-foreground'
        }`}
      >
        <span
          aria-hidden="true"
          className="flex h-3 w-3 items-center justify-center rounded-full border border-current text-[9px] font-bold leading-none"
        >
          !
        </span>
      </button>

      {isOpen && (
        <div
          role="listbox"
          aria-label={ll.ai.copilot.permission_mode()}
          className="absolute left-0 bottom-full mb-1 w-44 rounded-lg border border-border bg-popover text-popover-foreground shadow-lg z-50 p-1 space-y-0.5 animate-in fade-in zoom-in-95 duration-100"
          onMouseDown={(e) => e.stopPropagation()}
        >
          <button
            type="button"
            role="option"
            aria-selected={!alwaysTrustHighRisk}
            title={ll.ai.copilot.permission_request_approval_desc()}
            onClick={() => handleSelect(false)}
            className={`w-full flex items-center gap-1.5 px-2 py-1.5 rounded-md text-left text-[11px] transition-colors cursor-pointer ${
              !alwaysTrustHighRisk
                ? 'bg-primary/10 text-primary font-medium'
                : 'hover:bg-muted/70 text-foreground'
            }`}
          >
            <ShieldCheck className="h-3.5 w-3.5 shrink-0" />
            <span className="flex-1 truncate">{ll.ai.copilot.permission_request_approval()}</span>
            {!alwaysTrustHighRisk && <Check className="h-3 w-3 shrink-0" />}
          </button>

          <button
            type="button"
            role="option"
            aria-selected={alwaysTrustHighRisk}
            title={ll.ai.copilot.permission_full_access_desc()}
            onClick={() => handleSelect(true)}
            className={`w-full flex items-center gap-1.5 px-2 py-1.5 rounded-md text-left text-[11px] transition-colors cursor-pointer ${
              alwaysTrustHighRisk
                ? 'bg-amber-500/10 text-amber-700 dark:text-amber-300 font-medium'
                : 'hover:bg-muted/70 text-foreground'
            }`}
          >
            <ShieldAlert className="h-3.5 w-3.5 shrink-0" />
            <span className="flex-1 truncate">{ll.ai.copilot.permission_full_access()}</span>
            {alwaysTrustHighRisk && <Check className="h-3 w-3 shrink-0" />}
          </button>
        </div>
      )}
    </div>
  );
});
