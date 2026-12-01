import type { StateCreator } from 'zustand'
import type { Actions, State } from './state'

export interface SpaceState {
  spaceFinderOpen: boolean
  /** Which view the space finder opens on. */
  spaceFinderView: 'map' | 'changes'
}

export const createSpaceSlice: StateCreator<State & Actions, [], [], SpaceState> = () => ({
  spaceFinderOpen: false,
  spaceFinderView: 'map',
})
