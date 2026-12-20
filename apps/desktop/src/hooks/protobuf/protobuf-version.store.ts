import { create } from "zustand";

/**
 * Local invalidation epochs for Protobuf descriptor and session-binding data.
 * Every import/delete/confirm/remove mutation bumps the matching epoch so
 * decode query keys change immediately, even when the server-side version
 * string happens to look identical (for example after a duplicate confirm).
 */
type ProtobufQueryVersionState = {
  descriptorVersion: number;
  bindingVersion: number;
  bumpDescriptorVersion: () => void;
  bumpBindingVersion: () => void;
  resetProtobufQueryVersions: () => void;
};

export const useProtobufQueryVersionStore = create<ProtobufQueryVersionState>((set) => ({
  descriptorVersion: 0,
  bindingVersion: 0,
  bumpDescriptorVersion: () => {
    set((state) => ({ descriptorVersion: state.descriptorVersion + 1 }));
  },
  bumpBindingVersion: () => {
    set((state) => ({ bindingVersion: state.bindingVersion + 1 }));
  },
  resetProtobufQueryVersions: () => {
    set({ bindingVersion: 0, descriptorVersion: 0 });
  },
}));
