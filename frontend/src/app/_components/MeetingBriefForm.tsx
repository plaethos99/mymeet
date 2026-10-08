'use client';

import { useEffect, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { toast } from 'sonner';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { Label } from '@/components/ui/label';
import { Textarea } from '@/components/ui/textarea';

/** Mirrors `live_assist::brief::MeetingBrief` (camelCase). */
export interface MeetingBrief {
  name: string;
  nicknames: string[];
  role: string;
  agenda: string;
  workStatus: string;
  notes: string;
}

const EMPTY_BRIEF: MeetingBrief = { name: '', nicknames: [], role: '', agenda: '', workStatus: '', notes: '' };

/**
 * Meeting brief: who the user is and what they bring to this meeting. Saved in
 * the app and reused next time, so usually only the agenda and status change.
 */
export function MeetingBriefForm({ onSaved }: { onSaved?: (brief: MeetingBrief) => void }) {
  const [brief, setBrief] = useState<MeetingBrief>(EMPTY_BRIEF);
  const [nicknames, setNicknames] = useState('');
  const [dirty, setDirty] = useState(false);
  const [saving, setSaving] = useState(false);

  useEffect(() => {
    invoke<MeetingBrief>('live_assist_get_brief')
      .then(saved => {
        setBrief(saved);
        setNicknames(saved.nicknames.join(', '));
      })
      .catch(err => console.error('Failed to load meeting brief:', err));
  }, []);

  const set = <K extends keyof MeetingBrief>(key: K, value: MeetingBrief[K]) => {
    setBrief(prev => ({ ...prev, [key]: value }));
    setDirty(true);
  };

  const save = async () => {
    setSaving(true);
    try {
      const saved = await invoke<MeetingBrief>('live_assist_save_brief', {
        brief: { ...brief, nicknames: nicknames.split(',').map(n => n.trim()).filter(Boolean) },
      });
      setBrief(saved);
      setNicknames(saved.nicknames.join(', '));
      setDirty(false);
      toast.success('Meeting brief saved');
      onSaved?.(saved);
    } catch (err) {
      toast.error('Could not save the meeting brief', { description: String(err) });
    } finally {
      setSaving(false);
    }
  };

  const field = 'text-sm';
  return (
    <div className="space-y-3">
      <p className="text-xs text-gray-500">
        Answers use this brief together with the live transcript. You get an alert when your name is said.
      </p>
      <div className="grid grid-cols-2 gap-2">
        <div className="space-y-1">
          <Label className="text-xs">Your name</Label>
          <Input className={field} value={brief.name} onChange={e => set('name', e.target.value)} placeholder="e.g. Alex" />
        </div>
        <div className="space-y-1">
          <Label className="text-xs">Nicknames</Label>
          <Input
            className={field}
            value={nicknames}
            onChange={e => { setNicknames(e.target.value); setDirty(true); }}
            placeholder="e.g. Al, AJ"
            title="Other names people call you, comma-separated"
          />
        </div>
      </div>
      <div className="space-y-1">
        <Label className="text-xs">Your role</Label>
        <Input className={field} value={brief.role} onChange={e => set('role', e.target.value)} placeholder="Backend lead, payments team" />
      </div>
      <div className="space-y-1">
        <Label className="text-xs">Agenda (one item per line)</Label>
        <Textarea className={`${field} resize-y`} rows={3} value={brief.agenda} onChange={e => set('agenda', e.target.value)}
          placeholder={'1. Q3 rollout status\n2. Vendor contract\n3. Hiring'} />
      </div>
      <div className="space-y-1">
        <Label className="text-xs">What you&apos;re working on and progress</Label>
        <Textarea className={`${field} resize-y`} rows={4} value={brief.workStatus} onChange={e => set('workStatus', e.target.value)}
          placeholder="Payments API migration: 70% done. Auth and refunds done, webhooks left. ETA Oct 20. Blocked on vendor sandbox access." />
      </div>
      <div className="space-y-1">
        <Label className="text-xs">Notes (numbers, decisions, links you may be asked about)</Label>
        <Textarea className={`${field} resize-y`} rows={3} value={brief.notes} onChange={e => set('notes', e.target.value)} />
      </div>
      <Button size="sm" className="w-full" onClick={save} disabled={saving || !dirty}>
        {saving ? 'Saving…' : dirty ? 'Save brief' : 'Brief saved'}
      </Button>
    </div>
  );
}
