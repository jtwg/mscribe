// mscribe's stand-in for Neovim's src/xdiff (libxdiff, LGPL 2.1), so the
// Neovim mscribe bundles is built without LGPL code. mscribe's own code,
// under mscribe's licence; it declares only the interface
// Neovim's diff.c, linematch.c and lua/xdiff.c use, and no diff is done:
// xdl_diff() fails, so diff mode and vim.diff() report an error. mscribe
// doesn't use them (its Review Changes has its own diff).

#pragma once

#include <stddef.h>

#define XDF_NEED_MINIMAL (1 << 0)
#define XDF_IGNORE_WHITESPACE (1 << 1)
#define XDF_IGNORE_WHITESPACE_CHANGE (1 << 2)
#define XDF_IGNORE_WHITESPACE_AT_EOL (1 << 3)
#define XDF_IGNORE_CR_AT_EOL (1 << 4)
#define XDF_IGNORE_BLANK_LINES (1 << 7)
#define XDF_PATIENCE_DIFF (1 << 14)
#define XDF_HISTOGRAM_DIFF (1 << 15)
#define XDF_INDENT_HEURISTIC (1 << 23)

typedef struct {
  char *ptr;
  int size;
} mmfile_t;

typedef struct {
  char *ptr;
  int size;
} mmbuffer_t;

typedef struct {
  unsigned long flags;
  char **anchors;
  size_t anchors_nr;
} xpparam_t;

typedef struct {
  void *priv;
  int (*out_hunk)(void *, long, long, long, long, const char *, long);
  int (*out_line)(void *, mmbuffer_t *, int);
} xdemitcb_t;

typedef int (*xdl_emit_hunk_consume_func_t)(int start_a, int count_a, int start_b, int count_b,
                                            void *cb_data);

typedef struct {
  long ctxlen;
  long interhunkctxlen;
  unsigned long flags;
  xdl_emit_hunk_consume_func_t hunk_func;
} xdemitconf_t;

// Always fails (-1): there's no diff in mscribe's Neovim.
int xdl_diff(mmfile_t *mf1, mmfile_t *mf2, xpparam_t const *xpp, xdemitconf_t const *xecfg,
             xdemitcb_t *ecb);
