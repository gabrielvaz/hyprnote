import "@hypr/ui/styles/globals.css";
import "./styles/globals.css";

import { i18n } from "@lingui/core";
import { I18nProvider } from "@lingui/react";
import { detect, fromNavigator, fromStorage } from "@lingui/detect-locale";
import { QueryClient, QueryClientProvider, useQueries, useQueryClient } from "@tanstack/react-query";
import { CatchBoundary, createRouter, ErrorComponent, RouterProvider } from "@tanstack/react-router";
import { useEffect } from "react";
import ReactDOM from "react-dom/client";

import type { Context } from "@/types";
import { commands } from "@/types";
import { commands as authCommands } from "@hypr/plugin-auth";
import { commands as dbCommands } from "@hypr/plugin-db";
import { Toaster } from "@hypr/ui/components/ui/toast";
import { TooltipProvider } from "@hypr/ui/components/ui/tooltip";
import { ThemeProvider } from "@hypr/ui/contexts/theme";
import { createOngoingSessionStore, createSessionsStore } from "@hypr/utils/stores";
import { broadcastQueryClient } from "./utils";

import { messages as enMessages } from "./locales/en/messages";
import { messages as koMessages } from "./locales/ko/messages";
import { messages as ptBrMessages } from "./locales/pt-BR/messages";

import { routeTree } from "./routeTree.gen";

import * as Sentry from "@sentry/react";
import { defaultOptions } from "tauri-plugin-sentry-api";

const supportedLocales = { en: "English", "pt-BR": "Português (Brasil)", ko: "Korean" };
const defaultLocale = "en";

i18n.load({
  en: enMessages,
  ko: koMessages,
  "pt-BR": ptBrMessages,
});

// Asynchronously load and activate the detected locale
async function activateLocale() {
  let detectedLocale = detect(fromStorage("lang"), fromNavigator(), defaultLocale);

  if (!supportedLocales[detectedLocale as keyof typeof supportedLocales]) {
    console.warn(`Locale ${detectedLocale} not supported, falling back to ${defaultLocale}`);
    detectedLocale = defaultLocale;
  }

  try {
    // No dynamic import needed as messages are already loaded
    i18n.activate(detectedLocale!);
  } catch (error) {
    console.error(`Failed to load locale ${detectedLocale!}, falling back to ${defaultLocale}:`, error);
    if (i18n.locale !== defaultLocale) { // Check if default is already active
        i18n.activate(defaultLocale);
    }
  }
}

activateLocale();

const queryClient = new QueryClient({
  defaultOptions: {
    queries: {
      // for most case, we don't want cache
      gcTime: 0,
    },
  },
});

const sessionsStore = createSessionsStore();
const ongoingSessionStore = createOngoingSessionStore(sessionsStore);

const context: Context = {
  queryClient,
  ongoingSessionStore,
  sessionsStore,
};

const router = createRouter({
  routeTree,
  context: context as Required<Context>,
  defaultPreload: "intent",
  defaultViewTransition: false,
  // Since we're using React Query, we don't want loader calls to ever be stale
  // This will ensure that the loader is always called when the route is preloaded or visited
  defaultPreloadStaleTime: 0,
});

declare module "@tanstack/react-router" {
  interface Register {
    router: typeof router;
  }
}

commands.sentryDsn().then((dsn) => {
  Sentry.init({
    ...defaultOptions,
    dsn,
    // https://docs.sentry.io/platforms/javascript/guides/react/features/tanstack-router/
    integrations: [Sentry.tanstackRouterBrowserTracingIntegration(router)],
    tracesSampleRate: 1.0,
  });
});

const rootElement = document.getElementById("root")!;

function App() {
  const queryClient = useQueryClient();

  useEffect(() => {
    return broadcastQueryClient(queryClient);
  }, [queryClient]);

  const [userId, onboardingSessionId] = useQueries({
    queries: [
      {
        queryKey: ["auth-user-id"],
        queryFn: () => authCommands.getFromStore("auth-user-id"),
      },
      {
        queryKey: ["onboarding-session-id"],
        queryFn: () => dbCommands.onboardingSessionId(),
      },
    ],
  });

  if (!userId.data || !onboardingSessionId.data) {
    return null;
  }

  return (
    <RouterProvider
      router={router}
      context={{ ...context, userId: userId.data, onboardingSessionId: onboardingSessionId.data }}
    />
  );
}

if (!rootElement.innerHTML) {
  const root = ReactDOM.createRoot(rootElement);
  root.render(
    <CatchBoundary getResetKey={() => "error"} errorComponent={ErrorComponent}>
      <TooltipProvider delayDuration={700} skipDelayDuration={300}>
        <ThemeProvider defaultTheme="light">
          <QueryClientProvider client={queryClient}>
            <I18nProvider i18n={i18n}>
              <App />
              <Toaster
                position="bottom-left"
                expand={true}
                offset={16}
                duration={Infinity}
                swipeDirections={[]}
              />
            </I18nProvider>
          </QueryClientProvider>
        </ThemeProvider>
      </TooltipProvider>
    </CatchBoundary>,
  );
}
