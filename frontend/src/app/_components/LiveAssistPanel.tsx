'use client';

import { useCallback, useEffect, useRef, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { useRouter } from 'next/navigation';
import { Bell, ClipboardList, MessageSquareReply, PanelRightClose, Send, Settings2, Sparkles, Square } from 'lucide-react';
import { Button } from '@/components/ui/button';
import { Textarea } from '@/components/ui/textarea';
import { useTranscripts } from '@/contexts/TranscriptContext';
import { MeetingBriefForm } from './MeetingBriefForm';
import { LAST_REPLIES_KEY } from '@/components/MeetingDetails/MeetingReportView';

/**
 * LiveAssistPanel
 *
 * Brief tab: the meeting brief (name, agenda, work status) used by every answer.
 * Answers tab: the Answer button and reply history. The AI runs only when the
 * user presses Answer or asks a question; a name mention only raises an alert.
 * Answers come from the Live Assist model chain (Claude Haiku 5.5 → GPT-6 Luna
 * → DeepSeek by default) and stream in via `live-assist-event`.
 */

type AskMode = 'answer' | 'reply';
type Tab = 'brief' | 'answers';

interface LiveAssistEvent {
  requestId: string;
  kind: 'status' | 'delta' | 'reset' | 'done' | 'error';
  text?: string | null;
}

interface MentionEvent {
  matched: string;
  text: string;
  audioStartTime: number;
}

interface AskResult {
  answer: string;
  backend: string;
  model: string;
  provider?: string | null;
  usedFallback: boolean;
  transcriptCaughtUp: boolean;
}

interface Exchange {
  id: string;
  mode: AskMode;
  question: string;
  /** Recording time (seconds) when the user asked. */
  atSecs: number;
  answer: string;
  status: 'streaming' | 'done' | 'error' | 'interrupted';
  note?: string;
  source?: string;
  /** Transcript length when the reply finished, for the "new discussion" badge. */
  transcriptCountAtDone?: number;
}

interface LiveAssistPanelProps {
  isRecording: boolean;
  onCollapse: () => void;
}

const ALERT_SECONDS = 20;

const newRequestId = () =>
  typeof crypto !== 'undefined' && 'randomUUID' in crypto
    ? crypto.randomUUID()
    : `${Date.now()}-${Math.random().toString(16).slice(2)}`;

const formatTime = (secs: number) => {
  const total = Math.max(0, Math.floor(secs));
  return `${String(Math.floor(total / 60)).padStart(2, '0')}:${String(total % 60).padStart(2, '0')}`;
};

/** Two soft beeps; no audio file needed. */
function playAlertSound() {
  try {
    const ctx = new AudioContext();
    [0, 0.18].forEach(offset => {
      const osc = ctx.createOscillator();
      const gain = ctx.createGain();
      osc.frequency.value = 880;
      gain.gain.setValueAtTime(0.0001, ctx.currentTime + offset);
      gain.gain.exponentialRampToValueAtTime(0.15, ctx.currentTime + offset + 0.02);
      gain.gain.exponentialRampToValueAtTime(0.0001, ctx.currentTime + offset + 0.14);
      osc.connect(gain).connect(ctx.destination);
      osc.start(ctx.currentTime + offset);
      osc.stop(ctx.currentTime + offset + 0.15);
    });
    setTimeout(() => ctx.close(), 600);
  } catch (err) {
    console.warn('Could not play alert sound:', err);
  }
}

export function LiveAssistPanel({ isRecording, onCollapse }: LiveAssistPanelProps) {
  const router = useRouter();
  const { transcripts } = useTranscripts();
  const [tab, setTab] = useState<Tab>(isRecording ? 'answers' : 'brief');
  const [exchanges, setExchanges] = useState<Exchange[]>([]);
  const [question, setQuestion] = useState('');
  const [activeId, setActiveId] = useState<string | null>(null);
  const [mention, setMention] = useState<MentionEvent | null>(null);
  const activeIdRef = useRef<string | null>(null);
  const exchangesRef = useRef<Exchange[]>([]);
  const transcriptsRef = useRef(transcripts);
  const listRef = useRef<HTMLDivElement>(null);
  const inputRef = useRef<HTMLTextAreaElement>(null);

  exchangesRef.current = exchanges;
  transcriptsRef.current = transcripts;

  // A new recording starts with a clean reply history on the Answers tab.
  // When it ends, hand the replies to the meeting report.
  const wasRecordingRef = useRef(isRecording);
  useEffect(() => {
    if (isRecording) {
      setTab('answers');
      setExchanges([]);
      setMention(null);
    } else if (wasRecordingRef.current) {
      const replies = exchangesRef.current
        .filter(e => e.status === 'done' && e.answer.trim())
        .map(e => ({ atSecs: e.atSecs, question: e.mode === 'answer' ? e.question : '', answer: e.answer }));
      try {
        sessionStorage.setItem(LAST_REPLIES_KEY, JSON.stringify(replies));
      } catch (err) {
        console.warn('Could not keep replies for the meeting report:', err);
      }
    }
    wasRecordingRef.current = isRecording;
  }, [isRecording]);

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

  // Name mentioned: alert only. Never answers by itself.
  useEffect(() => {
    let unlisten: (() => void) | undefined;
    let cancelled = false;
    listen<MentionEvent>('live-assist-mention', ({ payload }) => {
      setMention(payload);
      setTab('answers');
      playAlertSound();
    }).then(fn => {
      if (cancelled) fn();
      else unlisten = fn;
    });
    return () => {
      cancelled = true;
      unlisten?.();
    };
  }, []);

  // The alert fades after a while if the user doesn't act on it.
  useEffect(() => {
    if (!mention) return;
    const timer = setTimeout(() => setMention(null), ALERT_SECONDS * 1000);
    return () => clearTimeout(timer);
  }, [mention]);

  // Keep the newest reply in view while it streams.
  useEffect(() => {
    listRef.current?.scrollTo({ top: listRef.current.scrollHeight });
  }, [exchanges]);

  const ask = useCallback(async (mode: AskMode, text: string) => {
    if (mode === 'answer' && !text.trim()) {
      inputRef.current?.focus();
      return;
    }

    // Clicking again while a reply streams means "the meeting moved on":
    // stop that reply and answer again with the latest transcript.
    const previousId = activeIdRef.current;
    if (previousId) {
      update(previousId, e => ({ ...e, status: 'interrupted' }));
      invoke('live_assist_cancel', { requestId: previousId }).catch(console.error);
    }

    const latest = transcriptsRef.current[transcriptsRef.current.length - 1];
    const atSecs = latest?.audio_end_time ?? latest?.audio_start_time ?? 0;
    const previousReplies = exchangesRef.current
      .filter(e => e.status === 'done' && e.answer.trim())
      .map(e => ({ atSecs: e.atSecs, question: e.mode === 'answer' ? e.question : '', answer: e.answer }));

    const id = newRequestId();
    activeIdRef.current = id;
    setActiveId(id);
    setMention(null);
    if (mode === 'answer') setQuestion('');
    setExchanges(prev => [...prev, { id, mode, question: text.trim(), atSecs, answer: '', status: 'streaming' }]);

    try {
      const result = await invoke<AskResult>('live_assist_ask', { requestId: id, question: text, mode, previousReplies });
      const via = result.provider ? `${result.model} via ${result.provider}` : result.model;
      update(id, e => ({
        ...e,
        answer: result.answer,
        status: 'done',
        source: `${via}${result.usedFallback ? ' (backup model)' : ''}`,
        note: result.transcriptCaughtUp ? undefined : 'The last few seconds of speech were still being transcribed.',
        transcriptCountAtDone: transcriptsRef.current.length,
      }));
    } catch (err) {
      const message = String(err);
      update(id, e => (e.status === 'interrupted'
        ? e
        : { ...e, status: message === 'Cancelled' ? 'interrupted' : 'error', note: message === 'Cancelled' ? undefined : message }));
    } finally {
      if (activeIdRef.current === id) {
        activeIdRef.current = null;
        setActiveId(null);
      }
    }
  }, [update]);

  const cancel = useCallback(() => {
    if (activeIdRef.current) {
      invoke('live_assist_cancel', { requestId: activeIdRef.current }).catch(console.error);
    }
  }, []);

  // Alt+R: Answer; Alt+A: focus the question box.
  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (!event.altKey || event.ctrlKey || event.metaKey) return;
      const key = event.key.toLowerCase();
      if (key === 'r' && isRecording) {
        event.preventDefault();
        ask('reply', '');
      } else if (key === 'a' && isRecording) {
        event.preventDefault();
        setTab('answers');
        setTimeout(() => inputRef.current?.focus(), 0);
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [ask, isRecording]);

  const busy = activeId !== null;
  const lastDone = [...exchanges].reverse().find(e => e.status === 'done');
  const newDiscussion = !busy && lastDone?.transcriptCountAtDone !== undefined
    && transcripts.length > lastDone.transcriptCountAtDone;

  const tabButton = (value: Tab, label: string, Icon: typeof Sparkles) => (
    <button
      onClick={() => setTab(value)}
      className={`flex flex-1 items-center justify-center gap-1.5 py-2 text-sm font-medium border-b-2 ${
        tab === value ? 'border-blue-600 text-blue-600' : 'border-transparent text-gray-500 hover:text-gray-800'
      }`}
    >
      <Icon className="w-4 h-4" />
      {label}
    </button>
  );

  return (
    <aside className="w-[360px] shrink-0 border-l border-gray-200 bg-white flex flex-col">
      <div className="flex items-center justify-between px-4 pt-3">
        <div className="flex items-center gap-2">
          <Sparkles className="w-4 h-4 text-blue-600" />
          <h2 className="text-sm font-semibold text-gray-900">Live Assist</h2>
          {isRecording && (
            <span className="flex items-center gap-1 text-[11px] text-green-700">
              <span className="h-1.5 w-1.5 rounded-full bg-green-600 animate-pulse" />
              Listening
            </span>
          )}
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
      <div className="flex px-4 border-b border-gray-200">
        {tabButton('brief', 'Brief', ClipboardList)}
        {tabButton('answers', 'Answers', MessageSquareReply)}
      </div>

      {tab === 'brief' ? (
        <div className="flex-1 overflow-y-auto px-4 py-3">
          <MeetingBriefForm />
        </div>
      ) : (
        <>
          {mention && (
            <div className="mx-4 mt-3 rounded-md border border-amber-300 bg-amber-50 px-3 py-2 text-sm">
              <div className="flex items-center gap-1.5 font-medium text-amber-800">
                <Bell className="w-4 h-4" />
                Your name was mentioned · {formatTime(mention.audioStartTime)}
              </div>
              <p className="mt-0.5 text-amber-900 line-clamp-2">“{mention.text}”</p>
            </div>
          )}

          <div ref={listRef} className="flex-1 overflow-y-auto px-4 py-3 space-y-4">
            {exchanges.length === 0 && (
              <div className="text-sm text-gray-500 space-y-2 pt-2">
                {isRecording ? (
                  <p>Press <span className="font-medium text-gray-700">Answer</span> (Alt+R) when you need to respond.
                    You&apos;ll get a reply based on the meeting so far and your brief.</p>
                ) : (
                  <p>Start recording to use Answer. Fill in the Brief first so replies know your name, agenda and progress.</p>
                )}
              </div>
            )}
            {exchanges.map((e, index) => (
              <div key={e.id} className="space-y-1.5">
                <div className="flex items-center gap-2 text-xs text-gray-500">
                  <span className="font-mono">{formatTime(e.atSecs)}</span>
                  <span className="font-medium">{e.mode === 'reply' ? 'Answer' : 'You asked'}</span>
                  {e.status === 'interrupted' && <span className="rounded bg-gray-100 px-1.5 text-[10px]">interrupted</span>}
                </div>
                {e.question && <p className="text-sm text-gray-900">{e.question}</p>}
                <div
                  className={`rounded-lg px-3 py-2 text-sm whitespace-pre-wrap ${
                    e.status === 'error' ? 'bg-red-50 text-red-700'
                      : e.status === 'interrupted' ? 'bg-gray-50 text-gray-400'
                      : 'bg-blue-50 text-gray-900'
                  }`}
                >
                  {e.answer || (e.status === 'streaming' ? <span className="text-gray-400">Writing…</span> : null)}
                  {e.status === 'error' && !e.answer && e.note}
                </div>
                {(e.source || (e.note && e.status !== 'error')) && (
                  <div className="text-[11px] text-gray-400 space-y-0.5">
                    {e.note && e.status !== 'error' && <p>{e.note}</p>}
                    {e.source && <p>{e.source}</p>}
                  </div>
                )}
                {newDiscussion && e.id === lastDone?.id && index === exchanges.length - 1 && (
                  <p className="text-[11px] text-blue-700">● New discussion since this reply. Press Answer to update.</p>
                )}
              </div>
            ))}
          </div>

          <div className="border-t border-gray-200 p-3 space-y-2">
            <Button
              className={`w-full h-11 text-base ${mention ? 'ring-4 ring-amber-300 animate-pulse' : ''}`}
              disabled={!isRecording}
              onClick={() => ask('reply', question)}
              title="Reply to the latest question aimed at you (Alt+R). Text in the box below is used as extra guidance."
            >
              <MessageSquareReply className="w-5 h-5" />
              {busy ? 'Answer again (latest)' : 'Answer'}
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
                disabled={!isRecording}
                className="resize-none text-sm min-h-[44px]"
              />
              {busy ? (
                <Button variant="outline" size="icon" title="Stop" onClick={cancel}>
                  <Square className="w-4 h-4" />
                </Button>
              ) : (
                <Button size="icon" title="Ask (Enter)" onClick={() => ask('answer', question)} disabled={!isRecording || !question.trim()}>
                  <Send className="w-4 h-4" />
                </Button>
              )}
            </div>
          </div>
        </>
      )}
    </aside>
  );
}
