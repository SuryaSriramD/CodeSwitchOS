import { cleanup, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it } from 'vitest';
import type { IdeTerminal } from './api';
import { TerminalSessionDetails } from './TerminalSessionDetails';
afterEach(cleanup);
const terminal=(overrides:Partial<IdeTerminal>={}):IdeTerminal=>({projectId:'one',sessionId:'shell',rootPath:'/project',phase:'running',output:'all checks passed',nextSequence:1,reset:false,message:null,observation:{startedAtMs:1000,endedAtMs:null,durationMs:null,exitCode:null,signal:null,commandCoverage:'unstructured',outputCoverage:'partial'},...overrides});
describe('shell-session observation',()=>{
 it('shows observed nonzero exit and timing independently of success prose',()=>{
  const session=terminal();session.phase='exited';session.observation={...session.observation,endedAtMs:2250,durationMs:1250,exitCode:7};
  const view=render(<TerminalSessionDetails session={session}/>);
  expect(screen.getByRole('status')).toHaveTextContent('Shell exit code: 7 · Observed duration: 1.25 s');
  expect(view.container.querySelectorAll('time')[0]).toHaveAttribute('datetime','1970-01-01T00:00:01.000Z');
  expect(view.container.querySelectorAll('time')[1]).toHaveAttribute('datetime','1970-01-01T00:00:02.250Z');
  expect(screen.getByText(/Partial, unstructured PTY output/)).toBeInTheDocument();
  expect(screen.queryByText('all checks passed')).not.toBeInTheDocument();
 });
 it('distinguishes a signal from an exit code and preserves unknown ownership',()=>{
  const session=terminal({phase:'unknown'});session.observation={...session.observation,endedAtMs:2000,durationMs:1000,signal:'Hangup'};
  render(<TerminalSessionDetails session={session}/>);
  expect(screen.getByRole('status')).toHaveTextContent('Shell ended by signal: Hangup');
  expect(screen.getByRole('status')).not.toHaveTextContent('exit code');
  expect(screen.getByRole('status')).toHaveTextContent('Process ownership unresolved');
  expect(screen.queryByText(/checks succeeded/i)).not.toBeInTheDocument();
 });
 it('keeps unobserved end and exit explicit while running or uncertain',()=>{
  const view=render(<TerminalSessionDetails session={terminal()}/>);
  expect(screen.getByRole('status')).toHaveTextContent('Shell session running');
  expect(screen.getByText('Not observed')).toBeInTheDocument();
  expect(screen.getByRole('status')).not.toHaveTextContent('duration');
  view.rerender(<TerminalSessionDetails session={terminal({phase:'unknown'})}/>);
  expect(screen.getByRole('status')).toHaveTextContent('Shell outcome unknown');
 });
});
