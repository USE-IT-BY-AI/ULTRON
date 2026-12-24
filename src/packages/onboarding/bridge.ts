import {
  createOnboardingClientImpl,
  type OnboardingClient,
  type OnboardingInvokeFn,
} from "./lib/bridgeImpl.ts";

export type { OnboardingClient, OnboardingInvokeFn };

/** Creates a typed Onboarding & Diagnostics IPC client backed by the package bridge implementation. */
export function createOnboardingClient(
  invokeFn: OnboardingInvokeFn
): OnboardingClient {
  return createOnboardingClientImpl(invokeFn);
}
