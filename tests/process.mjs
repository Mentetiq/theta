import { spawn } from 'node:child_process';

/** Spawn a local process for the e2e harness. */
export function launchProcess(command, args, options) {
  return spawn(command, args, options);
}
