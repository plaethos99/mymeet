'use client';

import { useEffect, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { Eye, EyeOff } from 'lucide-react';
import { toast } from 'sonner';
import { Button } from './ui/button';
import { Input } from './ui/input';
import { Label } from './ui/label';
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from './ui/select';
import { Switch } from './ui/switch';
import { Textarea } from './ui/textarea';

/** Mirrors `live_assist::settings::LiveAssistSettings` (camelCase). */
interface LiveAssistSettingsData {
  primary: 'openrouter' | 'deepseek';
  fallbackEnabled: boolean;
  openrouterModel: string;
  openrouterSort: 'latency' | 'throughput' | 'price';
  openrouterApiKey: string | null;
  deepseekBaseUrl: string;
  deepseekModel: string;
  deepseekApiKey: string | null;
  reasoningEffort: 'none' | 'minimal' | 'low' | 'medium' | 'high';
  maxAnswerTokens: number;
  aboutMe: string;
}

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

  const fallbackName = settings.primary === 'openrouter' ? 'DeepSeek' : 'OpenRouter';

  return (
    <div className="max-w-2xl space-y-8 pb-10">
      <p className="text-sm text-gray-600">
        Live Assist answers questions during a recording using the full transcript so far. Use the panel on the
        recording screen, or press Alt+R to get a suggested reply to the latest question aimed at you.
        The transcript is sent to the model provider you choose here.
      </p>

      <section className="space-y-3">
        <h3 className="text-base font-semibold text-gray-900">Routing</h3>
        <div className="space-y-1">
          <Label>Primary backend</Label>
          <Select value={settings.primary} onValueChange={v => set('primary', v as LiveAssistSettingsData['primary'])}>
            <SelectTrigger><SelectValue /></SelectTrigger>
            <SelectContent>
              <SelectItem value="openrouter">OpenRouter (GPT-6 Luna)</SelectItem>
              <SelectItem value="deepseek">DeepSeek API (direct)</SelectItem>
            </SelectContent>
          </Select>
        </div>
        <div className="flex items-center justify-between rounded-md border border-gray-200 px-3 py-2">
          <div>
            <p className="text-sm font-medium text-gray-900">Fall back to {fallbackName}</p>
            <p className="text-xs text-gray-500">Used if the primary backend errors, times out or has no key.</p>
          </div>
          <Switch checked={settings.fallbackEnabled} onCheckedChange={v => set('fallbackEnabled', v)} />
        </div>
        <div className="space-y-1">
          <Label>Reasoning effort</Label>
          <Select value={settings.reasoningEffort} onValueChange={v => set('reasoningEffort', v as LiveAssistSettingsData['reasoningEffort'])}>
            <SelectTrigger><SelectValue /></SelectTrigger>
            <SelectContent>
              <SelectItem value="none">None (fastest)</SelectItem>
              <SelectItem value="minimal">Minimal</SelectItem>
              <SelectItem value="low">Low (recommended)</SelectItem>
              <SelectItem value="medium">Medium</SelectItem>
              <SelectItem value="high">High (slowest)</SelectItem>
            </SelectContent>
          </Select>
          <p className="text-xs text-gray-500">
            Lower effort answers sooner. On DeepSeek, None/Minimal turn thinking off.
          </p>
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
        <h3 className="text-base font-semibold text-gray-900">OpenRouter</h3>
        <div className="space-y-1">
          <Label>Model</Label>
          <Input value={settings.openrouterModel} onChange={e => set('openrouterModel', e.target.value)} placeholder="openai/gpt-6-luna" />
        </div>
        <div className="space-y-1">
          <Label>Provider routing</Label>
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
          <Label>API key</Label>
          <SecretInput
            value={settings.openrouterApiKey}
            onChange={v => set('openrouterApiKey', v)}
            placeholder="Leave empty to use the OpenRouter key from Summary settings"
          />
        </div>
      </section>

      <section className="space-y-3">
        <h3 className="text-base font-semibold text-gray-900">DeepSeek (direct API)</h3>
        <div className="grid grid-cols-2 gap-3">
          <div className="space-y-1">
            <Label>Model</Label>
            <Input value={settings.deepseekModel} onChange={e => set('deepseekModel', e.target.value)} placeholder="deepseek-flash" />
          </div>
          <div className="space-y-1">
            <Label>Base URL</Label>
            <Input value={settings.deepseekBaseUrl} onChange={e => set('deepseekBaseUrl', e.target.value)} placeholder="https://api.deepseek.com" />
          </div>
        </div>
        <div className="space-y-1">
          <Label>API key</Label>
          <SecretInput value={settings.deepseekApiKey} onChange={v => set('deepseekApiKey', v)} placeholder="sk-…" />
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
