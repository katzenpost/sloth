PORTNAME=	sloth
DISTVERSION=	0.0.1
# The digest in the release tag's name, vX.Y.Z+b3-<digest>: set after the release, when the
# tarball is pinned in distinfo (docs/releasing.md). Empty before that.
BOLT_DIGEST=
CATEGORIES=	net-im
MASTER_SITES=	https://github.com/katzenpost/sloth/releases/download/v${DISTVERSION}+b3-${BOLT_DIGEST}/ \
		https://git.emcomm.cc/berlinmesh/reticulum/archive/${RETICULUM_COMMIT}.tar.gz?dummy=/:reticulum
DISTFILES=	${DISTNAME}${EXTRACT_SUFX} \
		berlinmesh-reticulum-${RETICULUM_COMMIT}_EC0.tar.gz:reticulum

# Not in the ports tree: kept in sloth's repository, packaging/freebsd/.
MAINTAINER=	ports@FreeBSD.org
COMMENT=	Private group chat for the terminal, over the Katzenpost mixnet
WWW=		https://github.com/katzenpost/sloth

# Its origin as if it were in the ports tree, not this directory's name.
PKGORIGIN=	net-im/sloth

LICENSE=	AGPLv3
LICENSE_FILE=	${WRKSRC}/LICENSE

LIB_DEPENDS=	libasound.so:audio/alsa-lib

USES=		cargo pkgconfig

OPTIONS_DEFINE=	DOCS

# The Rust Reticulum's crates come from git.emcomm.cc, a Forgejo that USES=cargo cannot fetch
# from, so they are left out of Makefile.crates, fetched as the archive above, and patched in
# below the way USES=cargo patches in its own git sources. RETICULUM_COMMIT is Cargo.lock's rev.
RETICULUM_COMMIT=	40cf0fec806b9bb6e9db8b5e5df9bb4b6cb43624
RETICULUM_CRATES=	announce arena bz2 cbor channel client engage hdlc hex id iface \
			ip-iface link lxmf msgpack packet resource router rrc transport

# interop/hushphone is a test harness with its own [patch.crates-io] cpal; USES=cargo would
# take that for sloth's and patch crates.io's cpal to RustAudio's, over sloth's cpal-bsd.
post-extract:
	@${RM} -r ${WRKSRC}/interop

# cpal-bsd is cpal 0.17.3 wrapping RustAudio's cpal 0.17.3 from git. Patched to a path, as
# USES=cargo does, the two would be the same package to cargo; cpal-bsd asks for no version.
CPAL_COMMIT=	fd3b945bffcaa493fa7cb5ceddf9db1f9330fd30
pre-patch:
	@${REINPLACE_CMD} -e '1,/^version = /s/^version = "0.17.3"$$/version = "0.17.3+upstream"/' \
		${WRKDIR}/cpal-${CPAL_COMMIT}/Cargo.toml

# files/Cargo.lock is sloth's with every git package a path package, as these patches make
# them (packaging/update-ports.sh writes it). With sloth's own, cargo would fetch every git
# source from the network even though each is patched; and a full cargo update, which
# do-configure would run, does that whatever the lock says. --workspace updates nothing.
CARGO_UPDATE_ARGS=	--workspace

# In Cargo.toml, not .cargo/config.toml: do-configure rewrites that and runs cargo update at once.
post-patch:
	@${CP} ${FILESDIR}/Cargo.lock ${WRKSRC}/Cargo.lock
	@${PRINTF} "\n[patch.'https://git.emcomm.cc/berlinmesh/reticulum']\n" >> ${WRKSRC}/Cargo.toml
.for c in ${RETICULUM_CRATES}
	@${TEST} -f ${WRKDIR}/reticulum/crates/reticulum-${c}/Cargo.toml || \
		{ ${ECHO_MSG} "reticulum-${c} is not in the archive"; exit 1; }
	@${ECHO_CMD} "reticulum-${c} = { path = '${WRKDIR}/reticulum/crates/reticulum-${c}' }" >> ${WRKSRC}/Cargo.toml
.endfor

post-install-DOCS-on:
	@${MKDIR} ${STAGEDIR}${DOCSDIR}
	${INSTALL_DATA} ${WRKSRC}/README.md ${WRKSRC}/CHANGELOG.md ${STAGEDIR}${DOCSDIR}

.include <bsd.port.mk>
