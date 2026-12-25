# $NetBSD$
#
# Not in pkgsrc: kept in sloth's repository, packaging/netbsd/.

DISTNAME=	sloth-0.0.1
# The digest in the release tag's name, vX.Y.Z+b3-<digest>: set after the release, when the
# tarball is pinned in distinfo (docs/releasing.md). Empty before that.
BOLT_DIGEST=
CATEGORIES=	chat
MASTER_SITES=	https://github.com/katzenpost/sloth/releases/download/v${PKGVERSION_NOREV}+b3-${BOLT_DIGEST}/

MAINTAINER=	pkgsrc-users@NetBSD.org
HOMEPAGE=	https://github.com/katzenpost/sloth
COMMENT=	Private group chat for the terminal, over the Katzenpost mixnet
LICENSE=	gnu-agpl-v3

RUST_REQ=	1.89.0
USE_LANGUAGES=	c c++
USE_TOOLS+=	pkg-config

INSTALLATION_DIRS=	share/doc/sloth

# rustc links without pkgsrc's wrappers, so the run path to libasound is given here.
RUSTFLAGS+=	-C link-arg=${COMPILER_RPATH_FLAG}${BUILDLINK_PREFIX.alsa-lib}/lib

# cargo-depends.mk adds the git sources' archives to DISTFILES before cargo.mk would set its
# default, so the source tarball is named here.
DISTFILES=	${DEFAULT_DISTFILES}

# cargo.mk fetches only crates.io crates. cargo-depends.mk also fetches an archive of each git
# source in Cargo.lock, and files/git-patches.toml points cargo at them; packaging/update-ports.sh
# writes both, and distinfo.
#
# cpal-bsd is cpal 0.17.3 wrapping RustAudio's cpal 0.17.3 from git. Patched to a path, the two
# would be the same package to cargo; cpal-bsd asks for no version.
CPAL_COMMIT=	fd3b945bffcaa493fa7cb5ceddf9db1f9330fd30

# files/Cargo.lock is sloth's with every git package a path package, as the patches make them
# (update-ports.sh writes it too): with sloth's own, cargo would want every git source again.
CARGO_ARGS=		build --release --locked ${DEFAULT_CARGO_ARGS}
CARGO_INSTALL_ARGS=	install --locked --path . --root ${DESTDIR}${PREFIX} ${DEFAULT_CARGO_ARGS}

pre-configure:
	${CP} ${FILESDIR}/Cargo.lock ${WRKSRC}/Cargo.lock
	${SED} -e 's,@WRKDIR@,${WRKDIR},g' ${FILESDIR}/git-patches.toml >>${WRKSRC}/Cargo.toml
	${SED} -e '1,/^version = /s/^version = "0.17.3"$$/version = "0.17.3+upstream"/' \
		${WRKDIR}/cpal-${CPAL_COMMIT}/Cargo.toml >${WRKDIR}/cpal-Cargo.toml
	${MV} ${WRKDIR}/cpal-Cargo.toml ${WRKDIR}/cpal-${CPAL_COMMIT}/Cargo.toml

post-install:
	${INSTALL_DATA} ${WRKSRC}/README.md ${WRKSRC}/CHANGELOG.md ${DESTDIR}${PREFIX}/share/doc/sloth

.include "cargo-depends.mk"

.include "../../audio/alsa-lib/buildlink3.mk"
.include "../../lang/rust/cargo.mk"
.include "../../mk/bsd.pkg.mk"
