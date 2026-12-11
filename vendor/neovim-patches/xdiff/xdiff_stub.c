// See xdiff.h: mscribe's Neovim has no diff (no LGPL libxdiff).

#include "xdiff.h"

int xdl_diff(mmfile_t *mf1, mmfile_t *mf2, xpparam_t const *xpp, xdemitconf_t const *xecfg,
             xdemitcb_t *ecb)
{
  (void)mf1;
  (void)mf2;
  (void)xpp;
  (void)xecfg;
  (void)ecb;
  return -1;
}
