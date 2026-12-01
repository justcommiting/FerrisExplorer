import { invoke } from '@tauri-apps/api/core'

export interface GitStatus {
  root: string
  branch: string
  /** Commits the branch has that its upstream lacks, and the reverse. */
  ahead: number
  behind: number
  marks: Record<string, string>
  /** Paths with changes in the index. */
  staged: string[]
}

export interface GitDiscard {
  done: string[]
  failures: [string, string][]
}

export interface BlameLine {
  line: number
  sha: string
  author: string
  /** Author time, Unix seconds. */
  time: number
  text: string
}

export interface GitBlame {
  lines: BlameLine[]
  /** The first 2000 lines only. */
  truncated: boolean
}

export const gitApi = {
  gitStatus: (dir: string) => invoke<GitStatus | null>('git_status', { dir }),
  gitDiff: (path: string) => invoke<void>('git_diff', { path }),
  gitStage: (paths: string[]) => invoke<void>('git_stage', { paths }),
  gitUnstage: (paths: string[]) => invoke<void>('git_unstage', { paths }),
  gitDiscard: (paths: string[]) => invoke<GitDiscard>('git_discard', { paths }),
  /** Resolves to the new commit's summary line. */
  gitCommit: (dir: string, message: string) => invoke<string>('git_commit', { dir, message }),
  /** The paths among `paths` that git ignores. */
  gitIgnored: (dir: string, paths: string[]) => invoke<string[]>('git_ignored', { dir, paths }),
  gitBlame: (path: string) => invoke<GitBlame>('git_blame', { path }),
}
