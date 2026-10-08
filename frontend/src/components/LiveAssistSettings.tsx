'use client';

import { useEffect, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { ArrowDown, ArrowUp, Eye, EyeOff } from 'lucide-react';
import { toast } from 'sonner';
import { Button } from './ui/button';
import { Input } from './ui/input';
import { Label } from './ui/label';
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from './ui/select';
import { Switch } from './ui/switch';
import { Textarea } from './ui/textarea';

type Backend = 'openrouter' | 'deepseek';

/** Mirrors `live_assist::settings::ChainStep` (camelCase). */
interface ChainStep {
  backend: Backend;
  model: string;
  enabled: boolean;
}

/** Mirrors `live_assist::settings::LiveAssistSettings` (camelCase). */
interface LiveAssistSettingsData {
  chain: ChainStep[];
  openrouterSort: 'latency' | 'throughput' | 'price';
  openrouterApiKey: string | null;
  deepseekBaseUrl: string;
  deepseekApiKey: string | null;
  reasoningEffort: 'none' | 'minimal' | 'low' | 'medium' | 'high';
  maxAnswerTokens: number;
  aboutMe: string;
}

const STEP_ROLES = ['First choice', 'Second choice', 'Failsafe', 'Failsafe', 'Failsafe'];

function SecretInput({ value, onChange, placeholder }: {
  value: string | null;
  onChange: (value: string) => void;
  placeholder: string;
}) {
  const [visible, setVisible] = useState(false);
  return (
    <div className="relative">
      <Input
        type={visible ? 'text' : 'password'}
        value={value ?? ''}
        onChange={e => onChange(e.target.value)}
        placeholder={placeholder}
        className="pr-10"
        autoComplete="off"
      />
      <Button
        type="button"
        variant="ghost"
        size="icon"
        className="absolute inset-y-0 right-0"
        onClick={() => setVisible(v => !v)}
        title={visible ? 'Hide' : 'Show'}
      >
        {visible ? <EyeOff className="h-4 w-4" /> : <Eye className="h-4 w-4" />}
      </Button>
    </div>
  );
}

export function LiveAssistSettings() {
  const [settings, setSettings] = useState<LiveAssistSettingsData | null>(null);
  const [saving, setSaving] = useState(false);

  useEffect(() => {
    invoke<LiveAssistSettingsData>('live_assist_get_settings')
      .then(setSettings)
      .catch(err => toast.error('Could not load Live Assist settings', { description: String(err) }));
  }, []);

  if (!settings) {
    return <p className="text-sm text-gray-500">Loading…</p>;
  }

  const set = <K extends keyof LiveAssistSettingsData>(key: K, value: LiveAssistSettingsData[K]) =>
    setSettings(prev => (prev ? { ...prev, [key]: value } : prev));

  const updateStep = (index: number, change: Partial<ChainStep>) =>
    set('chain', settings.chain.map((step, i) => (i === index ? { ...step, ...change } : step)));

  const moveStep = (index: number, delta: -1 | 1) => {
    const target = index + delta;
    if (target < 0 || target >= settings.chain.length) return;
    const chain = [...settings.chain];
    [chain[index], chain[target]] = [chain[target], chain[index]];
    set('chain', chain);
  };

  const save = async () => {
    setSaving(true);
    try {
      const saved = await invoke<LiveAssistSettingsData>('live_assist_save_settings', { settings });
      setSettings(saved);
      toast.success('Live Assist settings saved');
    } catch (err) {
      toast.error('Could not save Live Assist settings', { description: String(err) });
    } finally {
      setSaving(false);
    }
  };

  return (
    <div className="max-w-2xl space-y-8 pb-10">
      <p className="text-sm text-gray-600">
        Live Assist answers questions during a recording using the full transcript so far. Use the panel on the
        recording screen, or press Alt+R to get a suggested reply to the latest question aimed at you.
        The transcript is sent to the model providers you choose here.
      </p>

      <section className="space-y-3">
        <h3 className="text-base font-semibold text-gray-900">Answer models</h3>
        <p className="text-xs text-gray-500">
          Tried top to bottom. The next model is used only if the one above fails, is too slow to start, or has no API key.
        </p>
        <div className="space-y-2">
          {settings.chain.map((step, index) => (
            <div key={index} className="flex items-center gap-2 rounded-md border border-gray-200 px-3 py-2">
              <div className="flex flex-col">
                <Button type="button" variant="ghost" size="icon" className="h-5 w-5" disabled={index === 0}
                  onClick={() => moveStep(index, -1)} title="Move up">
                  <ArrowUp className="h-3 w-3" />
                </Button>
                <Button type="button" variant="ghost" size="icon" className="h-5 w-5"
                  disabled={index === settings.chain.length - 1} onClick={() => moveStep(index, 1)} title="Move down">
                  <ArrowDown className="h-3 w-3" />
                </Button>
              </div>
              <span className="w-24 shrink-0 text-xs font-medium text-gray-500">{STEP_ROLES[index]}</span>
              <Select value={step.backend} onValueChange={v => updateStep(index, { backend: v as Backend })}>
                <SelectTrigger className="w-36 shrink-0"><SelectValue /></SelectTrigger>
                <SelectContent>
                  <SelectItem value="openrouter">OpenRouter</SelectItem>
                  <SelectItem value="deepseek">DeepSeek API</SelectItem>
                </SelectContent>
              </Select>
              <Input
                value={step.model}
                onChange={e => updateStep(index, { model: e.target.value })}
                placeholder={step.backend === 'deepseek' ? 'deepseek-flash' : 'anthropic/claude-haiku-5.5'}
                className="min-w-0 flex-1"
              />
              <Switch checked={step.enabled} onCheckedChange={v => updateStep(index, { enabled: v })} />
            </div>
          ))}
        </div>
      </section>

      <section className="space-y-3">
        <h3 className="text-base font-semibold text-gray-900">Speed</h3>
        <div className="space-y-1">
          <Label>Reasoning effort</Label>
          <Select value={settings.reasoningEffort} onValueChange={v => set('reasoningEffort', v as LiveAssistSettingsData['reasoningEffort'])}>
            <SelectTrigger><SelectValue /></SelectTrigger>
            <SelectContent>
              <SelectItem value="none">None (fastest, recommended for meetings)</SelectItem>
              <SelectItem value="minimal">Minimal</SelectItem>
              <SelectItem value="low">Low</SelectItem>
              <SelectItem value="medium">Medium</SelectItem>
              <SelectItem value="high">High (slowest)</SelectItem>
            </SelectContent>
          </Select>
          <p className="text-xs text-gray-500">
            Thinking makes answers slower and costs more. With None, a model that hasn&apos;t started answering
            within 6 seconds hands over to the next one.
          </p>
        </div>
        <div className="space-y-1">
          <Label>OpenRouter provider routing</Label>
          <Select value={settings.openrouterSort} onValueChange={v => set('openrouterSort', v as LiveAssistSettingsData['openrouterSort'])}>
            <SelectTrigger><SelectValue /></SelectTrigger>
            <SelectContent>
              <SelectItem value="latency">Fastest first word (latency)</SelectItem>
              <SelectItem value="throughput">Fastest output speed (throughput)</SelectItem>
              <SelectItem value="price">Cheapest (price)</SelectItem>
            </SelectContent>
          </Select>
        </div>
        <div className="space-y-1">
          <Label>Max answer length (tokens)</Label>
          <Input
            type="number"
            min={100}
            max={4000}
            value={settings.maxAnswerTokens}
            onChange={e => set('maxAnswerTokens', Number(e.target.value) || 600)}
          />
        </div>
      </section>

      <section className="space-y-3">
        <h3 className="text-base font-semibold text-gray-900">API keys</h3>
        <div className="space-y-1">
          <Label>OpenRouter (used for Claude Haiku and GPT-6 Luna)</Label>
          <SecretInput
            value={settings.openrouterApiKey}
            onChange={v => set('openrouterApiKey', v)}
            placeholder="Leave empty to use the OpenRouter key from Summary settings"
          />
        </div>
        <div className="space-y-1">
          <Label>DeepSeek</Label>
          <SecretInput value={settings.deepseekApiKey} onChange={v => set('deepseekApiKey', v)} placeholder="sk-…" />
        </div>
        <div className="space-y-1">
          <Label>DeepSeek base URL</Label>
          <Input value={settings.deepseekBaseUrl} onChange={e => set('deepseekBaseUrl', e.target.value)} placeholder="https://api.deepseek.com" />
        </div>
      </section>

      <section className="space-y-3">
        <h3 className="text-base font-semibold text-gray-900">About you</h3>
        <Textarea
          value={settings.aboutMe}
          onChange={e => set('aboutMe', e.target.value)}
          rows={4}
          placeholder="e.g. I'm Sam, product manager for the payments team. I own the Q3 rollout and the vendor contract."
        />
        <p className="text-xs text-gray-500">Used so suggested replies sound like you and know your role.</p>
      </section>

      <Button onClick={save} disabled={saving}>{saving ? 'Saving…' : 'Save Live Assist settings'}</Button>
    </div>
  );
}
