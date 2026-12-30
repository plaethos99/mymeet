import React, { useState, useEffect } from "react";
import { getVersion } from '@tauri-apps/api/app';
import Image from 'next/image';

export function About() {
    const [currentVersion, setCurrentVersion] = useState<string>('');

    useEffect(() => {
        getVersion().then(setCurrentVersion).catch(console.error);
    }, []);

    const features = [
        {
            title: 'Answers on demand',
            text: 'Press Answer during a meeting and get a reply built from the conversation and your brief.',
        },
        {
            title: 'Summary when it ends',
            text: 'Agenda, decisions, action items and what it means for you, with charts. Save as HTML or PDF.',
        },
        {
            title: 'Local or cloud',
            text: 'Transcribe on your PC with TinyASR, Parakeet or Whisper, or in the cloud with Groq.',
        },
        {
            title: 'Your choice of models',
            text: 'Claude Haiku, GPT-6 Luna and DeepSeek in the order you set, each one a backup for the last.',
        },
    ];

    return (
        <div className="p-4 space-y-4 h-[80vh] overflow-y-auto">
            <div className="text-center">
                <div className="mb-3">
                    <Image
                        src="icon_128x128.png"
                        alt="MyMeeting Logo"
                        width={64}
                        height={64}
                        className="mx-auto"
                    />
                </div>
                <h1 className="text-xl font-bold text-gray-900">MyMeeting</h1>
                {currentVersion && <span className="text-sm text-gray-500">v{currentVersion}</span>}
                <p className="text-medium text-gray-600 mt-1">
                    Meeting transcripts, live answers and summaries.
                </p>
            </div>

            <div className="grid grid-cols-2 gap-2">
                {features.map(feature => (
                    <div key={feature.title} className="bg-gray-50 rounded p-3">
                        <h3 className="font-bold text-sm text-gray-900 mb-1">{feature.title}</h3>
                        <p className="text-xs text-gray-600 leading-relaxed">{feature.text}</p>
                    </div>
                ))}
            </div>

            <div className="pt-2 border-t border-gray-200 text-center">
                <p className="text-xs text-gray-400">
                    MyMeeting sends no usage data. Meetings, recordings and settings stay on this computer; only the
                    audio and text you send to your chosen AI providers leave it.
                </p>
            </div>
        </div>
    )
}
