import { useState, useEffect } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from './ui/select';
import { Input } from './ui/input';
import { Button } from './ui/button';
import { Label } from './ui/label';
import { Eye, EyeOff, Lock, Unlock } from 'lucide-react';
import { toast } from 'sonner';
import { ModelManager } from './WhisperModelManager';
import { ParakeetModelManager } from './ParakeetModelManager';
import { isLocalProvider } from '@/lib/transcription-model-readiness';


export interface TranscriptModelProps {
    provider: 'tinyasr' | 'localWhisper' | 'parakeet' | 'deepgram' | 'elevenLabs' | 'groq' | 'openai';
    model: string;
    apiKey?: string | null;
}

export interface TranscriptSettingsProps {
    transcriptModelConfig: TranscriptModelProps;
    setTranscriptModelConfig: (config: TranscriptModelProps) => void;
    onModelSelect?: () => void;
}

export function TranscriptSettings({ transcriptModelConfig, setTranscriptModelConfig, onModelSelect }: TranscriptSettingsProps) {
    const [apiKey, setApiKey] = useState<string | null>(transcriptModelConfig.apiKey || null);
    const [showApiKey, setShowApiKey] = useState<boolean>(false);
    const [isApiKeyLocked, setIsApiKeyLocked] = useState<boolean>(true);
    const [isLockButtonVibrating, setIsLockButtonVibrating] = useState<boolean>(false);
    const [uiProvider, setUiProvider] = useState<TranscriptModelProps['provider']>(transcriptModelConfig.provider);

    // Sync uiProvider when backend config changes (e.g., after model selection or initial load)
    useEffect(() => {
        setUiProvider(transcriptModelConfig.provider);
    }, [transcriptModelConfig.provider]);

    useEffect(() => {
        if (isLocalProvider(transcriptModelConfig.provider)) {
            setApiKey(null);
        }
    }, [transcriptModelConfig.provider]);

    const fetchApiKey = async (provider: string) => {
        try {

            const data = await invoke('api_get_transcript_api_key', { provider }) as string;

            setApiKey(data || '');
        } catch (err) {
            console.error('Error fetching API key:', err);
            setApiKey(null);
        }
    };
    const modelOptions = {
        tinyasr: [], // One model, included with the app
        localWhisper: [], // Model selection handled by ModelManager component
        parakeet: [], // Model selection handled by ParakeetModelManager component
        deepgram: ['nova-2-phonecall'],
        elevenLabs: ['eleven_multilingual_v2'],
        groq: ['whisper-large-v3-turbo', 'whisper-large-v3'],
        openai: ['gpt-4o'],
    };
    const requiresApiKey = uiProvider === 'deepgram' || uiProvider === 'elevenLabs' || uiProvider === 'openai' || uiProvider === 'groq';
    const [groqModel, setGroqModel] = useState<string>(
        transcriptModelConfig.provider === 'groq' ? transcriptModelConfig.model : modelOptions.groq[0]
    );
    const [isSavingCloud, setIsSavingCloud] = useState(false);

    const saveGroqConfig = async () => {
        if (!apiKey?.trim()) {
            toast.error('Enter your Groq API key first');
            return;
        }
        setIsSavingCloud(true);
        try {
            await invoke('api_save_transcript_config', {
                provider: 'groq',
                model: groqModel,
                apiKey: apiKey.trim(),
            });
            setTranscriptModelConfig({ provider: 'groq', model: groqModel, apiKey: apiKey.trim() });
            setIsApiKeyLocked(true);
            toast.success('Groq transcription enabled', {
                description: `${groqModel} will be used for new recordings.`,
            });
            onModelSelect?.();
        } catch (err) {
            console.error('Failed to save Groq transcription config:', err);
            toast.error('Could not save Groq settings', { description: String(err) });
        } finally {
            setIsSavingCloud(false);
        }
    };

    const [tinyAsrAvailable, setTinyAsrAvailable] = useState<boolean | null>(null);
    const [isSavingTinyAsr, setIsSavingTinyAsr] = useState(false);

    useEffect(() => {
        if (uiProvider !== 'tinyasr') return;
        invoke<boolean>('tinyasr_has_available_models')
            .then(setTinyAsrAvailable)
            .catch((err) => {
                console.error('Could not check the TinyASR model:', err);
                setTinyAsrAvailable(false);
            });
    }, [uiProvider]);

    const saveTinyAsrConfig = async () => {
        setIsSavingTinyAsr(true);
        try {
            await invoke('api_save_transcript_config', { provider: 'tinyasr', model: 'tinyasr-en', apiKey: null });
            setTranscriptModelConfig({ provider: 'tinyasr', model: 'tinyasr-en', apiKey: null });
            toast.success('TinyASR transcription enabled', {
                description: 'New recordings are transcribed on this PC.',
            });
            onModelSelect?.();
        } catch (err) {
            console.error('Failed to save TinyASR transcription config:', err);
            toast.error('Could not save TinyASR settings', { description: String(err) });
        } finally {
            setIsSavingTinyAsr(false);
        }
    };

    const handleInputClick = () => {
        if (isApiKeyLocked) {
            setIsLockButtonVibrating(true);
            setTimeout(() => setIsLockButtonVibrating(false), 500);
        }
    };

    const handleWhisperModelSelect = (modelName: string) => {
        // Always update config when model is selected, regardless of current provider
        // This ensures the model is set when user switches back
        setTranscriptModelConfig({
            ...transcriptModelConfig,
            provider: 'localWhisper', // Ensure provider is set correctly
            model: modelName
        });
        // Close modal after selection
        if (onModelSelect) {
            onModelSelect();
        }
    };

    const handleParakeetModelSelect = (modelName: string) => {
        // Always update config when model is selected, regardless of current provider
        // This ensures the model is set when user switches back
        setTranscriptModelConfig({
            ...transcriptModelConfig,
            provider: 'parakeet', // Ensure provider is set correctly
            model: modelName
        });
        // Close modal after selection
        if (onModelSelect) {
            onModelSelect();
        }
    };

    return (
        <div>
            <div>
                {/* <div className="flex justify-between items-center mb-4">
                    <h3 className="text-lg font-semibold text-gray-900">Transcript Settings</h3>
                </div> */}
                <div className="space-y-4 pb-6">
                    <div>
                        <Label className="block text-sm font-medium text-gray-700 mb-1">
                            Transcript Model
                        </Label>
                        <div className="flex space-x-2 mx-1">
                            <Select
                                value={uiProvider}
                                onValueChange={(value) => {
                                    const provider = value as TranscriptModelProps['provider'];
                                    setUiProvider(provider);
                                    if (!isLocalProvider(provider)) {
                                        fetchApiKey(provider);
                                    }
                                }}
                            >
                                <SelectTrigger className='focus:ring-1 focus:ring-blue-500 focus:border-blue-500'>
                                    <SelectValue placeholder="Select provider" />
                                </SelectTrigger>
                                <SelectContent>
                                    <SelectItem value="tinyasr">⚡ TinyASR (Included - Offline / English)</SelectItem>
                                    <SelectItem value="parakeet">⚡ Parakeet (670 MB download - Accurate)</SelectItem>
                                    <SelectItem value="localWhisper">🏠 Local Whisper (High Accuracy)</SelectItem>
                                    <SelectItem value="groq">☁️ Groq Whisper (Cloud - Fast)</SelectItem>
                                    {/* <SelectItem value="deepgram">☁️ Deepgram (Backup)</SelectItem>
                                    <SelectItem value="elevenLabs">☁️ ElevenLabs</SelectItem>
                                    <SelectItem value="openai">☁️ OpenAI</SelectItem> */}
                                </SelectContent>
                            </Select>

                            {!isLocalProvider(uiProvider) && (
                                <Select
                                    value={uiProvider === 'groq' ? groqModel : transcriptModelConfig.model}
                                    onValueChange={(value) => {
                                        const model = value as TranscriptModelProps['model'];
                                        if (uiProvider === 'groq') {
                                            // Saved together with the API key below
                                            setGroqModel(model);
                                            return;
                                        }
                                        setTranscriptModelConfig({ ...transcriptModelConfig, provider: uiProvider, model });
                                    }}
                                >
                                    <SelectTrigger className='focus:ring-1 focus:ring-blue-500 focus:border-blue-500'>
                                        <SelectValue placeholder="Select model" />
                                    </SelectTrigger>
                                    <SelectContent>
                                        {modelOptions[uiProvider].map((model) => (
                                            <SelectItem key={model} value={model}>{model}</SelectItem>
                                        ))}
                                    </SelectContent>
                                </Select>
                            )}

                        </div>
                    </div>

                    {uiProvider === 'tinyasr' && (
                        <div className="mx-1 space-y-3">
                            <p className="text-xs text-gray-500">
                                Runs on this PC and comes with MyMeeting, so there is nothing to download and no
                                audio leaves the computer. Transcribes English.
                                {transcriptModelConfig.provider === 'tinyasr' && ' TinyASR is the active transcription provider.'}
                            </p>
                            {tinyAsrAvailable === false && (
                                <p className="text-xs text-red-600">
                                    The TinyASR model files are missing. Extract the MyMeeting folder again, or choose another model.
                                </p>
                            )}
                            {transcriptModelConfig.provider !== 'tinyasr' && (
                                <Button type="button" onClick={saveTinyAsrConfig} disabled={isSavingTinyAsr || !tinyAsrAvailable}>
                                    {isSavingTinyAsr ? 'Saving…' : 'Use TinyASR for transcription'}
                                </Button>
                            )}
                        </div>
                    )}

                    {uiProvider === 'localWhisper' && (
                        <div className="mt-6">
                            <ModelManager
                                selectedModel={transcriptModelConfig.provider === 'localWhisper' ? transcriptModelConfig.model : undefined}
                                onModelSelect={handleWhisperModelSelect}
                                autoSave={true}
                            />
                        </div>
                    )}

                    {uiProvider === 'parakeet' && (
                        <div className="mt-6">
                            <ParakeetModelManager
                                selectedModel={transcriptModelConfig.provider === 'parakeet' ? transcriptModelConfig.model : undefined}
                                onModelSelect={handleParakeetModelSelect}
                                autoSave={true}
                            />
                        </div>
                    )}


                    {requiresApiKey && (
                        <div>
                            <Label className="block text-sm font-medium text-gray-700 mb-1">
                                API Key
                            </Label>
                            <div className="relative mx-1">
                                <Input
                                    type={showApiKey ? "text" : "password"}
                                    className={`pr-24 focus:ring-1 focus:ring-blue-500 focus:border-blue-500 ${isApiKeyLocked ? 'bg-gray-100 cursor-not-allowed' : ''
                                        }`}
                                    value={apiKey || ''}
                                    onChange={(e) => setApiKey(e.target.value)}
                                    disabled={isApiKeyLocked}
                                    onClick={handleInputClick}
                                    placeholder="Enter your API key"
                                />
                                {isApiKeyLocked && (
                                    <div
                                        onClick={handleInputClick}
                                        className="absolute inset-0 flex items-center justify-center bg-gray-100 bg-opacity-50 rounded-md cursor-not-allowed"
                                    />
                                )}
                                <div className="absolute inset-y-0 right-0 pr-1 flex items-center">
                                    <Button
                                        type="button"
                                        variant="ghost"
                                        size="icon"
                                        onClick={() => setIsApiKeyLocked(!isApiKeyLocked)}
                                        className={`transition-colors duration-200 ${isLockButtonVibrating ? 'animate-vibrate text-red-500' : ''
                                            }`}
                                        title={isApiKeyLocked ? "Unlock to edit" : "Lock to prevent editing"}
                                    >
                                        {isApiKeyLocked ? <Lock className="h-4 w-4" /> : <Unlock className="h-4 w-4" />}
                                    </Button>
                                    <Button
                                        type="button"
                                        variant="ghost"
                                        size="icon"
                                        onClick={() => setShowApiKey(!showApiKey)}
                                    >
                                        {showApiKey ? <EyeOff className="h-4 w-4" /> : <Eye className="h-4 w-4" />}
                                    </Button>
                                </div>
                            </div>
                        </div>
                    )}

                    {uiProvider === 'groq' && (
                        <div className="mx-1 space-y-3">
                            <p className="text-xs text-gray-500">
                                Speech is sent to Groq for transcription (billed per audio hour, 10s minimum per request;
                                MyMeeting groups speech into ~10s pieces). Get a key at console.groq.com.
                                {transcriptModelConfig.provider === 'groq' && ' Groq is the active transcription provider.'}
                            </p>
                            <Button type="button" onClick={saveGroqConfig} disabled={isSavingCloud}>
                                {isSavingCloud ? 'Saving…' : 'Use Groq for transcription'}
                            </Button>
                        </div>
                    )}
                </div>
            </div>
        </div >
    )
}








