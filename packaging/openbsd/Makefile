# Not in the ports tree: kept in sloth's repository, packaging/openbsd/.

COMMENT =		private terminal group chat over the Katzenpost mixnet

V =			0.0.1
# The digest in the release tag's name, vX.Y.Z+b3-<digest>: set after the release, when the
# tarball is pinned in distinfo (docs/releasing.md). Empty before that.
BOLT_DIGEST =
DISTNAME =		sloth-${V}
CATEGORIES =		net

HOMEPAGE =		https://github.com/katzenpost/sloth

# AGPL-3.0-only
PERMIT_PACKAGE =	Yes

WANTLIB +=		${MODCARGO_WANTLIB} c++ c++abi m sndio

SITES =			https://github.com/katzenpost/sloth/releases/download/v${V}+b3-${BOLT_DIGEST}/

MODULES =		devel/cargo
CONFIGURE_STYLE =	cargo

# devel/cargo fetches only crates.io crates. git.inc fetches an archive of each git source in
# Cargo.lock, and files/git-patches.toml points cargo at them; packaging/update-ports.sh
# writes both, and crates.inc and distinfo.
.include "git.inc"

# cpal-bsd is cpal 0.17.3 wrapping RustAudio's cpal 0.17.3 from git. Patched to a path, the two
# would be the same package to cargo; cpal-bsd asks for no version.
CPAL_COMMIT =		fd3b945bffcaa493fa7cb5ceddf9db1f9330fd30

# files/Cargo.lock is sloth's with every git package a path package, as the patches make them
# (update-ports.sh writes it too): with sloth's own, cargo would want every git source again.
MODCARGO_BUILD_ARGS +=	--locked
MODCARGO_INSTALL_ARGS +=	--locked

pre-configure:
	cp ${FILESDIR}/Cargo.lock ${WRKSRC}/Cargo.lock
	sed -e 's,@WRKDIR@,${WRKDIR},g' ${FILESDIR}/git-patches.toml >>${WRKSRC}/Cargo.toml
	sed -i -e '1,/^version = /s/^version = "0.17.3"$$/version = "0.17.3+upstream"/' \
		${WRKDIR}/cpal-${CPAL_COMMIT}/Cargo.toml

post-install:
	${INSTALL_DATA_DIR} ${PREFIX}/share/doc/sloth
	${INSTALL_DATA} ${WRKSRC}/README.md ${WRKSRC}/CHANGELOG.md ${PREFIX}/share/doc/sloth

.include "crates.inc"

.include <bsd.port.mk>
