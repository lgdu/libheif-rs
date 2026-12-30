// SPDX-License-Identifier: LGPL-3.0-or-later
// Additional client-only rounds. Keep the P19 per-cycle accounting separate.
static void* cycle(void* unused) {
  (void)unused;
  barrier();
  assert(!heif_init(NULL).code);
  barrier();
  barrier();
  heif_deinit();
  return NULL;
}

static void* retire(void* session) {
  check(session, 59);
  heif_encoder_release(session);
  return NULL;
}

static void across_shutdown(int discovery, char** dirs) {
  heif_encoder* retained[2][2];
  for (int pass = 0; pass < 2; ++pass) {
    // Race first use, then the last matching deinit. No application-level
    // reference to the registry remains after the threads exit.
    pthread_t threads[workers];
    for (int k = 0; k < workers; ++k)
      assert(!pthread_create(&threads[k], NULL, cycle, NULL));
    barrier();
    barrier();
    heif_context* ctx = heif_context_alloc();
    assert(ctx);
    for (int i = 0; i < 2; ++i) {
      if (!discovery) {
        const heif_plugin_info* info = NULL;
        assert(!heif_load_plugin(dirs[4+i], &info).code && info);
      }
      retained[pass][i] = open_session(ctx, i);
      check(retained[pass][i], 12 + pass);
    }
    heif_context_free(ctx);
    barrier();
    for (int k = 0; k < workers; ++k) assert(!pthread_join(threads[k], NULL));
    for (int i = 0; i < 2; ++i) {
      assert(events[i].starts == rounds + 1 && events[i].stops == rounds);
      assert(events[i].sessions == pass + 1);
      check(retained[0][i], 67);
    }
  }

  // Both generations remain callable after shutdown. Retire each module's
  // last session on another thread in the opposite order to its peer.
  for (int pass = 0; pass < 2; ++pass) {
    pthread_t threads[2];
    for (int i = 0; i < 2; ++i)
      assert(!pthread_create(&threads[i], NULL, retire, retained[i ^ pass][i]));
    for (int i = 0; i < 2; ++i) {
      assert(!pthread_join(threads[i], NULL));
      assert(events[i].sessions == 1 - pass);
      assert(events[i].stops == rounds + pass);
      if (pass == 0) continue;
#ifdef _WIN32
      assert(!GetModuleHandleW(i ? L"p193-b.dll" : L"p193-a.dll"));
#else
      assert(!dlopen(dirs[4+i], RTLD_NOW | RTLD_NOLOAD));
#endif
    }
  }
  fprintf(stderr, "P21.7 shutdown: 16 callers, 2 modules, 4 retained sessions, 2 final unloads\n");
}
