'use client';

import { useCallback, useEffect, useId, useRef, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import ReactMarkdown from 'react-markdown';
import remarkGfm from 'remark-gfm';
import { Copy, FileDown, FolderOpen, Loader2, Printer, RefreshCw, Sparkles } from 'lucide-react';
import { toast } from 'sonner';
import { Button } from '@/components/ui/button';

/**
 * Meeting summary written from the user's perspective (Live Assist). Shows the
 * Markdown with Mermaid charts rendered, and exports it as a standalone HTML
 * file or prints it (choose "Microsoft Print to PDF" for a PDF).
 */

interface ReportResult {
  markdown: string;
  folder: string;
  model?: string | null;
  renamedTo?: string | null;
}

interface PreviousReply {
  atSecs: number;
  question: string;
  answer: string;
}

/** Replies from the recording screen, handed over when a meeting ends. */
export const LAST_REPLIES_KEY = 'live_assist_last_replies';

const TRANSCRIPT_HEADING = '\n## Full transcript\n';

let mermaidReady: Promise<typeof import('mermaid').default> | null = null;
function loadMermaid() {
  mermaidReady ??= import('mermaid').then(({ default: mermaid }) => {
    mermaid.initialize({ startOnLoad: false, theme: 'neutral', securityLevel: 'strict', fontFamily: 'inherit' });
    return mermaid;
  });
  return mermaidReady;
}

function MermaidChart({ code }: { code: string }) {
  const id = `mmd-${useId().replace(/[^a-zA-Z0-9]/g, '')}`;
  const [svg, setSvg] = useState<string | null>(null);
  const [failed, setFailed] = useState(false);

  useEffect(() => {
    let cancelled = false;
    loadMermaid()
      .then(mermaid => mermaid.render(id, code))
      .then(({ svg }) => { if (!cancelled) setSvg(svg); })
      .catch(err => {
        console.warn('Chart could not be drawn:', err);
        if (!cancelled) setFailed(true);
      });
    return () => { cancelled = true; };
  }, [id, code]);

  if (failed) return <pre className="text-xs">{code}</pre>;
  if (!svg) return <div className="h-40 animate-pulse rounded bg-gray-100" />;
  return <div className="report-chart my-4 flex justify-center" dangerouslySetInnerHTML={{ __html: svg }} />;
}

function splitTranscript(markdown: string): [string, string | null] {
  const at = markdown.indexOf(TRANSCRIPT_HEADING);
  if (at < 0) return [markdown, null];
  const transcript = markdown
    .slice(at + TRANSCRIPT_HEADING.length)
    .replace(/<\/?details>|<summary>.*?<\/summary>/g, '')
    .trim();
  return [markdown.slice(0, at), transcript];
}

const REPORT_CSS = `
body{font-family:-apple-system,"Segoe UI",Roboto,Helvetica,Arial,sans-serif;color:#111827;max-width:860px;margin:32px auto;padding:0 24px;line-height:1.55}
h1{font-size:1.8em;margin-bottom:.2em}h2{border-bottom:1px solid #e5e7eb;padding-bottom:.2em;margin-top:1.6em}
table{border-collapse:collapse;width:100%;margin:1em 0}th,td{border:1px solid #e5e7eb;padding:6px 10px;text-align:left;vertical-align:top}
th{background:#f9fafb}blockquote{border-left:3px solid #93c5fd;margin:0;padding:.2em 1em;color:#374151;background:#f8fafc}
.report-chart{display:flex;justify-content:center;margin:16px 0}.report-chart svg{max-width:100%;height:auto}
details summary{cursor:pointer;color:#2563eb}pre{white-space:pre-wrap}
@media print{body{margin:0}h2{break-after:avoid}.report-chart,table{break-inside:avoid}}
`;

export function MeetingReportView({ meetingId, meetingTitle, fromRecording, extraContext, onTitleChange }: {
  meetingId: string;
  meetingTitle: string;
  fromRecording: boolean;
  /** "Add context for AI summary" text from the transcript side. */
  extraContext?: string;
  onTitleChange?: (title: string) => void;
}) {
  const [report, setReport] = useState<ReportResult | null>(null);
  const [loading, setLoading] = useState(true);
  const [generating, setGenerating] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const contentRef = useRef<HTMLDivElement>(null);
  const autoStartedRef = useRef(false);
  // Read through refs so typing context or sidebar updates don't reload the summary.
  const extraContextRef = useRef(extraContext);
  extraContextRef.current = extraContext;
  const onTitleChangeRef = useRef(onTitleChange);
  onTitleChangeRef.current = onTitleChange;

  const generate = useCallback(async (replies?: PreviousReply[]) => {
    setGenerating(true);
    setError(null);
    try {
      const result = await invoke<ReportResult>('live_assist_generate_report', {
        meetingId,
        replies: replies ?? null,
        extraContext: extraContextRef.current?.trim() || null,
      });
      setReport(result);
      if (result.renamedTo) onTitleChangeRef.current?.(result.renamedTo);
      toast.success('Summary ready', result.model ? { description: `Written by ${result.model}` } : undefined);
    } catch (err) {
      setError(String(err));
    } finally {
      setGenerating(false);
    }
  }, [meetingId]);

  // Load the saved report; right after a meeting, write it automatically.
  useEffect(() => {
    let cancelled = false;
    setLoading(true);
    invoke<ReportResult | null>('live_assist_get_report', { meetingId })
      .then(saved => {
        if (cancelled) return;
        setReport(saved);
        if (!saved && fromRecording && !autoStartedRef.current) {
          autoStartedRef.current = true;
          let replies: PreviousReply[] = [];
          try {
            replies = JSON.parse(sessionStorage.getItem(LAST_REPLIES_KEY) ?? '[]');
            sessionStorage.removeItem(LAST_REPLIES_KEY);
          } catch {
            // No replies from the recording screen; the report works without them.
          }
          void generate(replies);
        }
      })
      .catch(err => !cancelled && setError(String(err)))
      .finally(() => !cancelled && setLoading(false));
    return () => { cancelled = true; };
  }, [meetingId, fromRecording, generate]);

  const standaloneHtml = () => {
    const body = contentRef.current?.innerHTML ?? '';
    const title = meetingTitle.replace(/[<>&]/g, '');
    return `<!doctype html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1"><title>${title} – Meeting summary</title><style>${REPORT_CSS}</style></head><body>${body}</body></html>`;
  };

  // Keep an HTML copy with the charts drawn, so remote access (phone) shows
  // the same summary. Waits until every chart has finished rendering.
  useEffect(() => {
    if (!report) return;
    let cancelled = false;
    let tries = 0;
    const timer = setInterval(() => {
      tries += 1;
      const box = contentRef.current;
      const pendingCharts = box?.querySelectorAll('.animate-pulse').length ?? 1;
      if (cancelled || !box || (pendingCharts > 0 && tries < 40)) return;
      clearInterval(timer);
      invoke('live_assist_save_report_html', { meetingId, html: standaloneHtml() }).catch(err =>
        console.warn('Could not keep an HTML copy of the summary:', err),
      );
    }, 500);
    return () => {
      cancelled = true;
      clearInterval(timer);
    };
    // standaloneHtml reads the rendered page; re-run only when the summary changes.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [report, meetingId]);

  const saveHtml = async () => {
    try {
      const path = await invoke<string>('live_assist_save_report_html', { meetingId, html: standaloneHtml() });
      toast.success('HTML summary saved', { description: path });
    } catch (err) {
      toast.error('Could not save the HTML summary', { description: String(err) });
    }
  };

  const print = () => {
    // Print only the report; choose "Microsoft Print to PDF" to get a PDF.
    document.body.classList.add('printing-report');
    const cleanup = () => {
      document.body.classList.remove('printing-report');
      window.removeEventListener('afterprint', cleanup);
    };
    window.addEventListener('afterprint', cleanup);
    window.print();
  };

  const copyMarkdown = async () => {
    if (!report) return;
    await navigator.clipboard.writeText(report.markdown);
    toast.success('Summary copied as Markdown');
  };

  const openFolder = () =>
    invoke('live_assist_open_report_folder', { meetingId }).catch(err => toast.error(String(err)));

  if (loading) {
    return <div className="flex flex-1 items-center justify-center text-sm text-gray-500"><Loader2 className="mr-2 h-4 w-4 animate-spin" />Loading summary…</div>;
  }

  const [body, transcript] = report ? splitTranscript(report.markdown) : ['', null];

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <div className="flex flex-wrap items-center gap-2 border-b border-gray-200 bg-white px-4 py-2">
        <Button size="sm" variant="outline" onClick={() => generate()} disabled={generating}>
          {generating ? <Loader2 className="h-4 w-4 animate-spin" /> : <RefreshCw className="h-4 w-4" />}
          {report ? 'Regenerate' : 'Generate summary'}
        </Button>
        {report && (
          <>
            <Button size="sm" variant="outline" onClick={copyMarkdown}><Copy className="h-4 w-4" />Markdown</Button>
            <Button size="sm" variant="outline" onClick={saveHtml}><FileDown className="h-4 w-4" />Save HTML</Button>
            <Button size="sm" variant="outline" onClick={print}><Printer className="h-4 w-4" />Print / PDF</Button>
            <Button size="sm" variant="ghost" onClick={openFolder} title="Open the folder with the .md and .html files">
              <FolderOpen className="h-4 w-4" />
            </Button>
          </>
        )}
      </div>

      <div className="flex-1 overflow-y-auto bg-white">
        {generating && (
          <div className="mx-6 mt-4 flex items-center gap-2 rounded-md bg-blue-50 px-3 py-2 text-sm text-blue-800">
            <Sparkles className="h-4 w-4" />
            Writing your meeting summary from the transcript, your brief and the replies you got…
          </div>
        )}
        {error && (
          <div className="mx-6 mt-4 rounded-md bg-red-50 px-3 py-2 text-sm text-red-700">{error}</div>
        )}
        {!report && !generating && !error && (
          <div className="px-6 py-10 text-center text-sm text-gray-500">
            No summary yet. It is written automatically when a meeting ends. For earlier meetings, generate one to
            get the meeting summarized by agenda item, with decisions, action
            items, what it means for you, and charts.
          </div>
        )}
        {report && (
          <div id="meeting-report" ref={contentRef} className="prose prose-sm max-w-none px-6 py-5 prose-table:text-sm prose-th:bg-gray-50">
            <ReactMarkdown
              remarkPlugins={[remarkGfm]}
              components={{
                code({ className, children, ...props }) {
                  if (className?.includes('language-mermaid')) {
                    return <MermaidChart code={String(children).trim()} />;
                  }
                  return <code className={className} {...props}>{children}</code>;
                },
                // Charts render as blocks; don't wrap them in <pre>.
                pre({ children }) {
                  return <>{children}</>;
                },
              }}
            >
              {body}
            </ReactMarkdown>
            {transcript && (
              <>
                <h2>Full transcript</h2>
                <details>
                  <summary>Show transcript</summary>
                  <pre className="whitespace-pre-wrap text-xs">{transcript.replace(/ {2}$/gm, '')}</pre>
                </details>
              </>
            )}
          </div>
        )}
      </div>
    </div>
  );
}
