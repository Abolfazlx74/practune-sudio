import React from 'react';
import {
  Music2,
  Sliders,
  Mic2,
  Library,
  Sparkles,
  Settings as SettingsIcon,
  Save,
  Copy,
} from 'lucide-react';
import type { Project } from '../types';

export type TabType = 'dashboard' | 'workspace' | 'visualization' | 'practice' | 'settings';

interface NavbarProps {
  activeTab: TabType;
  setActiveTab: (tab: TabType) => void;
  hasAudio: boolean;
  hasTranscription: boolean;
  activeProject?: Project | null;
  isDirty?: boolean;
  onSaveProject?: () => void;
  onSaveAsProject?: () => void;
}

export const Navbar: React.FC<NavbarProps> = ({
  activeTab,
  setActiveTab,
  hasAudio,
  hasTranscription,
  activeProject,
  isDirty = false,
  onSaveProject,
  onSaveAsProject,
}) => {
  return (
    <header className="h-16 border-b border-slate-800/80 bg-slate-950/85 backdrop-blur-xl sticky top-0 z-40 px-6 flex items-center justify-between shadow-[0_4px_24px_rgba(0,0,0,0.35)]">
      <div className="flex items-center gap-3">
        <div className="w-10 h-10 rounded-xl bg-gradient-to-tr from-cyan-500 via-blue-600 to-indigo-600 flex items-center justify-center shadow-lg shadow-cyan-500/20 ring-1 ring-white/15">
          <Music2 className="w-5 h-5 text-white" />
        </div>
        <div>
          <div className="flex items-center gap-2">
            <span className="text-xl font-bold tracking-tight bg-gradient-to-r from-white via-slate-200 to-cyan-400 bg-clip-text text-transparent">
              Practune Studio
            </span>
          </div>
          {hasAudio && (
            <div className="flex items-center gap-1.5 text-[11px] text-slate-400">
              <span className="truncate max-w-[160px] font-mono" title={activeProject ? activeProject.name : 'Untitled'}>
                {activeProject ? activeProject.name : 'Untitled Project'}
              </span>
              {isDirty && (
                <span className="flex items-center gap-1 text-[10px] text-amber-400 font-mono">
                  <span className="w-1.5 h-1.5 rounded-full bg-amber-400 animate-pulse"></span>
                  Unsaved
                </span>
              )}
            </div>
          )}
        </div>
      </div>

      <nav className="flex items-center gap-1 bg-slate-900/80 border border-slate-800/90 p-1 rounded-xl shadow-inner">
        <button
          onClick={() => setActiveTab('dashboard')}
          className={`flex items-center gap-2 px-3.5 py-1.5 rounded-lg text-sm font-medium transition-all ${
            activeTab === 'dashboard'
              ? 'bg-slate-800/95 text-cyan-300 border border-slate-700/70 shadow-sm'
              : 'border border-transparent text-slate-400 hover:text-slate-200 hover:bg-slate-800/40'
          }`}
        >
          <Library className="w-4 h-4" />
          Dashboard
        </button>

        <button
          onClick={() => setActiveTab('workspace')}
          className={`flex items-center gap-2 px-3.5 py-1.5 rounded-lg text-sm font-medium transition-all ${
            activeTab === 'workspace'
              ? 'bg-slate-800/95 text-cyan-300 border border-slate-700/70 shadow-sm'
              : 'border border-transparent text-slate-400 hover:text-slate-200 hover:bg-slate-800/40'
          }`}
        >
          <Sliders className="w-4 h-4" />
          Audio Workspace
          {hasAudio && <span className="w-2 h-2 rounded-full bg-emerald-400"></span>}
        </button>

        <button
          onClick={() => setActiveTab('visualization')}
          disabled={!hasTranscription}
          className={`flex items-center gap-2 px-3.5 py-1.5 rounded-lg text-sm font-medium transition-all ${
            activeTab === 'visualization'
              ? 'bg-slate-800/95 text-cyan-300 border border-slate-700/70 shadow-sm'
              : hasTranscription
              ? 'border border-transparent text-slate-400 hover:text-slate-200 hover:bg-slate-800/40'
              : 'border border-transparent text-slate-600 cursor-not-allowed opacity-60'
          }`}
          title={!hasTranscription ? 'Transcribe audio first to view' : ''}
        >
          <Sparkles className="w-4 h-4" />
          Analysis & Visualizer
          {hasTranscription && <span className="w-2 h-2 rounded-full bg-cyan-400"></span>}
        </button>

        <button
          onClick={() => setActiveTab('practice')}
          disabled={!hasTranscription}
          className={`flex items-center gap-2 px-3.5 py-1.5 rounded-lg text-sm font-medium transition-all ${
            activeTab === 'practice'
              ? 'bg-slate-800/95 text-cyan-300 border border-slate-700/70 shadow-sm'
              : hasTranscription
              ? 'border border-transparent text-slate-400 hover:text-slate-200 hover:bg-slate-800/40'
              : 'border border-transparent text-slate-600 cursor-not-allowed opacity-60'
          }`}
          title={!hasTranscription ? 'Transcribe audio first to practice' : ''}
        >
          <Mic2 className="w-4 h-4" />
          Practice Studio
          {hasTranscription && <span className="w-2 h-2 rounded-full bg-amber-400 animate-pulse"></span>}
        </button>

        {hasAudio && onSaveProject && (
          <button
            onClick={onSaveProject}
            className="flex items-center gap-1.5 px-3 py-1.5 rounded-lg border border-transparent text-sm font-medium transition-all text-slate-300 hover:text-white hover:bg-slate-800/40 cursor-pointer"
            title={isDirty ? 'Save Project (Unsaved Changes)' : 'Project Saved'}
          >
            <Save className={`w-4 h-4 ${isDirty ? 'text-cyan-400' : 'text-slate-400'}`} />
            <span>Save</span>
          </button>
        )}

        {hasAudio && onSaveAsProject && (
          <button
            onClick={onSaveAsProject}
            className="p-1.5 rounded-lg border border-transparent text-sm font-medium transition-all text-slate-400 hover:text-slate-200 hover:bg-slate-800/40 cursor-pointer"
            title="Save As Copy"
          >
            <Copy className="w-4 h-4" />
          </button>
        )}

        <button
          onClick={() => setActiveTab('settings')}
          className={`p-1.5 rounded-lg text-sm font-medium transition-all ${
            activeTab === 'settings'
              ? 'bg-slate-800/95 text-cyan-300 border border-slate-700/70 shadow-sm'
              : 'border border-transparent text-slate-400 hover:text-slate-200 hover:bg-slate-800/40'
          }`}
          title="Studio Settings"
        >
          <SettingsIcon className="w-4 h-4" />
        </button>
      </nav>
    </header>
  );
};
