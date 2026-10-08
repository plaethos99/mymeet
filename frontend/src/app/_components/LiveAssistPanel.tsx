'use client';

import { useCallback, useEffect, useRef, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { useRouter } from 'next/navigation';
import { MessageSquareReply, PanelRightClose, Send, Settings2, Sparkles, Square } from 'lucide-react';
import { Button } from '@/components/ui/button';
import { Textarea } from '@/components/ui/textarea';

/**
 * LiveAssistPanel
 *
 * Mid-meeting Q&A. Sends the whole transcript so far plus the question to the
 * Live Assist model chain (Claude Haiku 5.5 → GPT-6 Luna → DeepSeek by
 * default) and streams the answer in via `live-assist-event`.
 */

type AskMode = 'answer' | 'reply';

interface LiveAssistEvent {
  requestId: string;
  kind: 'status' | 'delta' | 'reset' | 'done' | 'error';
  text?: string | null;
  backend?: string | null;
  model?: string | null;
  provider?: string | null;
}

interface AskResult {
  answer: string;
  backend: string;
  model: string;
  provider?: string | null;
  usedFallback: boolean;
  transcriptSegments: number;
  transcriptCaughtUp: boolean;
}

interface Exchange {
  id: string;
  mode: AskMode;
  question: string;
  answer: string;
  status: 'streaming' | 'done' | 'error';
  note?: string;
  source?: string;
}

interface LiveAssistPanelProps {
  onCollapse: () => void;
}

const newRequestId = () =>
  typeof crypto !== 'undefined' && 'randomUUID' in crypto
    ? crypto.randomUUID()
    : `${Date.now()}-${Math.random().toString(16).slice(2)}`;

export function LiveAssistPanel({ onCollapse }: LiveAssistPanelProps) {
  const router = useRouter();
  const [exchanges, setExchanges] = useState<Exchange[]>([]);
  const [question, setQuestion] = useState('');
  const [activeId, setActiveId] = useState<string | null>(null);
  const activeIdRef = useRef<string | null>(null);
  const listRef = useRef<HTMLDivElement>(null);
  const inputRef = useRef<HTMLTextAreaElement>(null);

  const update = useCallback((id: string, change: (e: Exchange) => Exchange) => {
    setExchanges(prev => prev.map(e => (e.id === id ? change(e) : e)));
  }, []);

  // Stream answer text into the matching exchange.
  useEffect(() => {
    let unlisten: (() => void) | undefined;
    let cancelled = false;
    listen<LiveAssistEvent>('live-assist-event', ({ payload }) => {
      switch (payload.kind) {
        case 'delta':
          update(payload.requestId, e => ({ ...e, answer: e.answer + (payload.text ?? '') }));
          break;
        case 'reset':
          update(payload.requestId, e => ({ ...e, answer: '' }));
          break;
        case 'status':
          update(payload.requestId, e => ({ ...e, note: payload.text ?? undefined }));
          break;
      }
    }).then(fn => {
      if (cancelled) fn();
      else unlisten = fn;
    });
    return () => {
      cancelled = true;
      unlisten?.();
    };
  }, [update]);

  // Keep the newest answer in view while it streams.
  useEffect(() => {
    listRef.current?.scrollTo({ top: listRef.current.scrollHeight });
  }, [exchanges]);

  const ask = useCallback(async (mode: AskMode, text: string) => {
    if (activeIdRef.current) return;
    if (mode === 'answer' && !text.trim()) {
      inputRef.current?.focus();
      return;
    }
    const id = newRequestId();
    activeIdRef.current = id;
    setActiveId(id);
    setQuestion('');
    setExchanges(prev => [...prev, { id, mode, question: text.trim(), answer: '', status: 'streaming' }]);

    try {
      const result = await invoke<AskResult>('live_assist_ask', { requestId: id, question: text, mode });
      const via = result.provider ? `${result.model} via ${result.provider}` : result.model;
      update(id, e => ({
        ...e,
        answer: result.answer,
        status: 'done',
        source: `${via}${result.usedFallback ? ' (fallback)' : ''}`,
        note: result.transcriptCaughtUp ? undefined : 'The last few seconds of speech were still being transcribed.',
      }));
    } catch (err) {
      const message = String(err);
      update(id, e => ({ ...e, status: message === 'Cancelled' ? 'done' : 'error', note: message }));
    } finally {
      activeIdRef.current = null;
      setActiveId(null);
    }
  }, [update]);

  const cancel = useCallback(() => {
    if (activeIdRef.current) {
      invoke('live_assist_cancel', { requestId: activeIdRef.current }).catch(console.error);
    }
  }, []);

  // Alt+R: suggest a reply; Alt+A: focus the question box.
  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (!event.altKey || event.ctrlKey || event.metaKey) return;
      const key = event.key.toLowerCase();
      if (key === 'r') {
        event.preventDefault();
        ask('reply', '');
      } else if (key === 'a') {
        event.preventDefault();
        inputRef.current?.focus();
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [ask]);

  const busy = activeId !== null;

  return (
    <aside className="w-[360px] shrink-0 border-l border-gray-200 bg-white flex flex-col">
      <div className="flex items-center justify-between px-4 py-3 border-b border-gray-200">
        <div className="flex items-center gap-2">
          <Sparkles className="w-4 h-4 text-blue-600" />
          <h2 className="text-sm font-semibold text-gray-900">Live Assist</h2>
        </div>
        <div className="flex items-center">
          <Button variant="ghost" size="icon" title="Live Assist settings" onClick={() => router.push('/settings?tab=liveAssist')}>
            <Settings2 className="w-4 h-4" />
          </Button>
          <Button variant="ghost" size="icon" title="Hide panel" onClick={onCollapse}>
            <PanelRightClose className="w-4 h-4" />
          </Button>
        </div>
      </div>

      <div ref={listRef} className="flex-1 overflow-y-auto px-4 py-3 space-y-4">
        {exchanges.length === 0 && (
          <div className="text-sm text-gray-500 space-y-2 pt-2">
            <p>Ask anything about this meeting. The whole transcript so far is sent with your question.</p>
            <p>
              <span className="font-medium text-gray-700">Suggest my reply</span> (Alt+R) drafts what you can say
              to the latest question aimed at you.
            </p>
          </div>
        )}
        {exchanges.map(e => (
          <div key={e.id} className="space-y-1.5">
            <div className="text-xs font-medium text-gray-500">
              {e.mode === 'reply' ? 'Suggested reply' : 'You asked'}
              {e.question && <span className="block text-sm font-normal text-gray-900 mt-0.5">{e.question}</span>}
            </div>
            <div
              className={`rounded-lg px-3 py-2 text-sm whitespace-pre-wrap ${
                e.status === 'error' ? 'bg-red-50 text-red-700' : 'bg-gray-50 text-gray-900'
              }`}
            >
              {e.answer || (e.status === 'streaming' ? <span className="text-gray-400">Thinking…</span> : null)}
              {e.status === 'error' && !e.answer && e.note}
            </div>
            {(e.source || (e.note && e.status !== 'error')) && (
              <div className="text-[11px] text-gray-400 space-y-0.5">
                {e.note && e.status !== 'error' && <p>{e.note}</p>}
                {e.source && <p>{e.source}</p>}
              </div>
            )}
          </div>
        ))}
      </div>

      <div className="border-t border-gray-200 p-3 space-y-2">
        <Button
          variant="outline"
          size="sm"
          className="w-full"
          disabled={busy}
          onClick={() => ask('reply', question)}
          title="Draft what to say to the latest question aimed at you (Alt+R). Text in the box is used as extra guidance."
        >
          <MessageSquareReply className="w-4 h-4" />
          Suggest my reply
        </Button>
        <div className="flex gap-2 items-end">
          <Textarea
            ref={inputRef}
            value={question}
            onChange={ev => setQuestion(ev.target.value)}
            onKeyDown={ev => {
              if (ev.key === 'Enter' && !ev.shiftKey) {
                ev.preventDefault();
                ask('answer', question);
              }
            }}
            placeholder="Ask about this meeting… (Alt+A)"
            rows={2}
            className="resize-none text-sm min-h-[44px]"
          />
          {busy ? (
            <Button variant="outline" size="icon" title="Stop" onClick={cancel}>
              <Square className="w-4 h-4" />
            </Button>
          ) : (
            <Button size="icon" title="Ask (Enter)" onClick={() => ask('answer', question)} disabled={!question.trim()}>
              <Send className="w-4 h-4" />
            </Button>
          )}
        </div>
      </div>
    </aside>
  );
}
