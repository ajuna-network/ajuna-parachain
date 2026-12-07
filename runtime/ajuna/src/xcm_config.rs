// Ajuna Node
// Copyright (C) 2022 BlogaTech AG

// This program is free software: you can redistribute it and/or modify
// it under the terms of the GNU Affero General Public License as published by
// the Free Software Foundation, either version 3 of the License, or
// (at your option) any later version.

// This program is distributed in the hope that it will be useful,
// but WITHOUT ANY WARRANTY; without even the implied warranty of
// MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
// GNU Affero General Public License for more details.

// You should have received a copy of the GNU Affero General Public License
// along with this program.  If not, see <http://www.gnu.org/licenses/>.

//! XCM configuration for Ajuna.

use super::{
	AJUN, AccountId, AssetRegistry, Assets, Balance, Balances, MessageQueue, ParachainInfo,
	ParachainSystem, PolkadotXcm, Runtime, RuntimeCall, RuntimeEvent, RuntimeHoldReason,
	RuntimeOrigin, TreasuryAccount, XcmpQueue,
};
use crate::weights;
use core::marker::PhantomData;
use cumulus_primitives_core::{AggregateMessageOrigin, GlobalConsensus, ParaId};
use frame_support::{
	pallet_prelude::{Get, PalletInfoAccess, Weight},
	parameter_types,
	traits::{
		Contains, ContainsPair, Everything, LinearStoragePrice, Nothing, TransformOrigin,
		fungible::HoldConsideration,
	},
};
use frame_system::EnsureRoot;
use orml_traits::{location::Reserve, parameter_type_with_key};
use orml_xcm_support::IsNativeConcrete;
use orml_xtokens::RelativeReserveProvider;
use pallet_xcm::XcmPassthrough;
use parachains_common::{AssetIdForTrustBackedAssets, message_queue::ParaIdToSibling};
use parity_scale_codec::{Decode, DecodeWithMemTracking, Encode, MaxEncodedLen};
use polkadot_parachain_primitives::primitives::Sibling;
use polkadot_runtime_common::xcm_sender::NoPriceForMessageDelivery;
use scale_info::TypeInfo;
use sp_core::ConstU32;
use sp_runtime::traits::Convert;
use sp_std::{
	convert::{From, Into},
	prelude::*,
};
use xcm::latest::prelude::*;
#[allow(deprecated)]
use xcm_builder::CurrencyAdapter;
use xcm_builder::{
	AccountId32Aliases, AllowKnownQueryResponses, AllowSubscriptionsFrom,
	AllowTopLevelPaidExecutionFrom, AllowUnpaidExecutionFrom, Case,
	DenyReserveTransferToRelayChain, DenyThenTry, DescribeAllTerminal, DescribeFamily,
	EnsureXcmOrigin, FixedRateOfFungible, FixedWeightBounds, FrameTransactionalProcessor,
	FungiblesAdapter, HashedDescription, NoChecking, ParentAsSuperuser, ParentIsPreset,
	RelayChainAsNative, SiblingParachainAsNative, SiblingParachainConvertsVia,
	SignedAccountId32AsNative, SignedToAccountId32, SovereignSignedViaLocation, TakeWeightCredit,
	TrailingSetTopicAsId, WithComputedOrigin,
};
use xcm_executor::{XcmExecutor, traits::JustTry};
use xcm_primitives::{AsAssetLocation, ConvertedRegisteredAssetId};

parameter_types! {
	pub const MaxInstructions: u32 = 100;
}

/// Supported local Currencies. Keep this to AJUN,
/// other assets will be handled through AssetRegistry pallet
#[derive(
	Encode,
	Decode,
	DecodeWithMemTracking,
	Eq,
	PartialEq,
	Copy,
	Clone,
	Debug,
	PartialOrd,
	Ord,
	TypeInfo,
	MaxEncodedLen,
)]
pub enum CurrencyId {
	AJUN,
}

/// Converts a Locaction into a CurrencyId. Used by XCMP LocalAssetTransactor for asset
/// filtering: we only accept Assets that are convertable to a "CurrencyId".
/// other assets will be handled through AssetRegistry pallet
impl Convert<Location, Option<CurrencyId>> for CurrencyIdConvert {
	fn convert(location: Location) -> Option<CurrencyId> {
		let self_para_id: u32 = ParachainInfo::parachain_id().into();

		match location.unpack() {
			// that's how xTokens with Karura, Bifrost, Moonriver refers to AJUN
			(1, [Parachain(id), AJUN_GENERAL_KEY]) if *id == self_para_id => Some(CurrencyId::AJUN),
			// that's how the Asset Hub refers to AJUN
			(1, [Parachain(id)]) if *id == self_para_id => Some(CurrencyId::AJUN),
			// same for local location spec. we don't care if parents is 0 or 1
			(0, [AJUN_GENERAL_KEY]) => Some(CurrencyId::AJUN),
			(0, []) => Some(CurrencyId::AJUN),
			_ => None,
		}
	}
}

/// Converts a Asset into a CurrencyId, using the defined Location.
impl Convert<Asset, Option<CurrencyId>> for CurrencyIdConvert {
	fn convert(asset: Asset) -> Option<CurrencyId> {
		Self::convert(asset.id.0)
	}
}

parameter_types! {
	pub const RelayChainLocation: Location = Location::parent();
	pub AssetHubLocation: Location = Location::new(1, [Parachain(1000)]);
	pub const RelayNetwork: NetworkId = Polkadot;
	pub RelayChainOrigin: RuntimeOrigin = cumulus_pallet_xcm::Origin::Relay.into();
	// The universal location within the global consensus system
	pub UniversalLocation: InteriorLocation =
		[GlobalConsensus(RelayNetwork::get()), Parachain(ParachainInfo::parachain_id().into())].into();
	pub AssetsPalletLocation: Location =
		PalletInstance(<Assets as PalletInfoAccess>::index() as u8).into();
	pub CheckingAccount: AccountId = PolkadotXcm::check_account();
}

/// Type for specifying how a `Location` can be converted into an `AccountId`. This is used
/// when determining ownership of accounts for asset transacting and when attempting to use XCM
/// `Transact` in order to determine the dispatch Origin.
pub type LocationToAccountId = (
	// The parent (Relay-chain) origin converts to the default `AccountId`.
	ParentIsPreset<AccountId>,
	// Sibling parachain origins convert to AccountId via the `ParaIdParaId::into`.
	SiblingParachainConvertsVia<Sibling, AccountId>,
	// Straight up local `AccountId32` origins just alias directly to `AccountId`.
	AccountId32Aliases<RelayNetwork, AccountId>,
	// Foreign locations alias into accounts according to a hash of their standard description.
	HashedDescription<AccountId, DescribeFamily<DescribeAllTerminal>>,
);

/// Means for transacting AJUN only.
#[allow(deprecated)]
pub type LocalNativeTransactor = CurrencyAdapter<
	// Use this currency:
	Balances,
	// Matcher: matches concrete fungible assets whose `id` could be converted into `CurrencyId`.
	IsNativeConcrete<CurrencyId, CurrencyIdConvert>,
	// Do a simple punn to convert an AccountId32 Location into a native chain account ID:
	LocationToAccountId,
	// Our chain's account ID type (we can't get away without mentioning it explicitly):
	AccountId,
	// We don't track any teleports.
	(),
>;

/// `AssetId/Balancer` converter for `TrustBackedAssets`
pub type TrustBackedAssetsConvertedConcreteId =
	assets_common::TrustBackedAssetsConvertedConcreteId<AssetsPalletLocation, Balance>;

/// Means for transacting assets besides the native currency on this chain.
/// Even if we currently don't plan to use this for arbitrary assets on our chain,
/// there is no harm in allowing asset transactions via xcm
pub type LocalFungiblesTransactor = FungiblesAdapter<
	// Use this fungibles implementation:
	Assets,
	// Use this currency when it is a fungible asset matching the given location or name:
	TrustBackedAssetsConvertedConcreteId,
	// Convert an XCM Location into a local account id:
	LocationToAccountId,
	// Our chain's account ID type (we can't get away without mentioning it explicitly):
	AccountId,
	// We don't track any teleports of `Assets`.
	NoChecking,
	// We don't track any teleports of `Assets`, but a placeholder account is provided due to trait
	// bounds.
	CheckingAccount,
>;

/// Means for transacting reserved fungible assets.
/// AsAssetLocation uses pallet_asset_registry to convert between AssetId and Location.
/// This will be used for DOT derivatives through pallet AssetRegistry
pub type ReservedFungiblesTransactor = FungiblesAdapter<
	// Use this fungibles implementation:
	Assets,
	// Use this currency when it is a registered fungible asset matching the given location or name
	// Assets not found in AssetRegistry will not be used
	ConvertedRegisteredAssetId<
		AssetIdForTrustBackedAssets,
		Balance,
		AsAssetLocation<AssetIdForTrustBackedAssets, AssetRegistry>,
		JustTry,
	>,
	// Convert an XCM Location into a local account id:
	LocationToAccountId,
	// Our chain's account ID type (we can't get away without mentioning it explicitly):
	AccountId,
	// We don't track any teleports of `Assets`.
	NoChecking,
	// We don't track any teleports of `Assets`, but a placeholder account is provided due to trait
	// bounds.
	CheckingAccount,
>;

/// This is the type we use to convert an (incoming) XCM origin into a local `Origin` instance,
/// ready for dispatching a transaction with Xcm's `Transact`. There is an `OriginKind` which can
/// biases the kind of local `Origin` it will become.
pub type XcmOriginToTransactDispatchOrigin = (
	// Sovereign account converter; this attempts to derive an `AccountId` from the origin location
	// using `LocationToAccountId` and then turn that into the usual `Signed` origin. Useful for
	// foreign chains who want to have a local sovereign account on this chain which they control.
	SovereignSignedViaLocation<LocationToAccountId, RuntimeOrigin>,
	// Native converter for Relay-chain (Parent) location; will converts to a `Relay` origin when
	// recognised.
	RelayChainAsNative<RelayChainOrigin, RuntimeOrigin>,
	// Native converter for sibling Parachains; will convert to a `SiblingPara` origin when
	// recognised.
	SiblingParachainAsNative<cumulus_pallet_xcm::Origin, RuntimeOrigin>,
	// Superuser converter for the Relay-chain (Parent) location. This will allow it to issue a
	// transaction from the Root origin.
	ParentAsSuperuser<RuntimeOrigin>,
	// Native signed account converter; this just converts an `AccountId32` origin into a normal
	// `Origin::Signed` origin of the same 32-byte value.
	SignedAccountId32AsNative<RelayNetwork, RuntimeOrigin>,
	// Xcm origins can be represented natively under the Xcm pallet's Xcm origin.
	XcmPassthrough<RuntimeOrigin>,
);

pub struct ParentOrParentsExecutivePlurality;
impl Contains<Location> for ParentOrParentsExecutivePlurality {
	fn contains(location: &Location) -> bool {
		matches!(location.unpack(), (1, []) | (1, [Plurality { id: BodyId::Executive, .. }]))
	}
}

pub struct ParentOrSiblings;
impl Contains<Location> for ParentOrSiblings {
	fn contains(location: &Location) -> bool {
		matches!(location.unpack(), (1, []) | (1, _))
	}
}

// The barrier decides if we spend time executing an incoming XCM message
pub type Barrier = TrailingSetTopicAsId<
	DenyThenTry<
		DenyReserveTransferToRelayChain,
		(
			TakeWeightCredit,
			// Expected responses are OK.
			AllowKnownQueryResponses<PolkadotXcm>,
			// Allow XCMs with some computed origins to pass through.
			WithComputedOrigin<
				(
					// If the message is one that immediately attempts to pay for execution, then
					// allow it.
					AllowTopLevelPaidExecutionFrom<Everything>,
					// Parent, its pluralities (i.e. governance bodies), and the Fellows plurality
					// get free execution.
					AllowUnpaidExecutionFrom<ParentOrParentsExecutivePlurality>,
					// Subscriptions for version tracking are OK.
					AllowSubscriptionsFrom<ParentOrSiblings>,
				),
				UniversalLocation,
				ConstU32<8>,
			>,
		),
	>,
>;

pub struct ReserveAssetsFrom<T>(PhantomData<T>);
impl<T: Get<Location>> ContainsPair<Asset, Location> for ReserveAssetsFrom<T> {
	fn contains(asset: &Asset, origin: &Location) -> bool {
		let prefix = T::get();
		log::trace!(target: "xcm::AssetsFrom", "prefix: {prefix:?}, origin: {origin:?}, asset: {asset:?}");
		&prefix == origin
	}
}
pub struct OnlyTeleportNative;
impl Contains<(Location, Vec<Asset>)> for OnlyTeleportNative {
	fn contains(t: &(Location, Vec<Asset>)) -> bool {
		let self_para_id: u32 = ParachainInfo::parachain_id().into();
		t.1.iter().any(|asset| {
			log::trace!(target: "xcm::OnlyTeleportNative", "Asset requested to be teleported: {asset:?}");

			if let Asset { id: AssetId(asset_loc), fun: Fungible(_a) } = asset {
				match asset_loc.unpack() {
					(0, []) => true,
					(1, [Parachain(id)]) if *id == self_para_id => true,
					_ => false,
				}
			} else {
				false
			}
		})
	}
}

/// A `TakeRevenue` implementation that deposits the collected XCM fees to a 32 byte account.
///
/// Replacement for `cumulus_primitives_utility::XcmFeesTo32ByteAccount`, which was removed from
/// the polkadot-sdk in polkadot-stable2603.
pub struct XcmFeesTo32ByteAccount<FungiblesMutateAdapter, AccountId, ReceiverAccount>(
	PhantomData<(FungiblesMutateAdapter, AccountId, ReceiverAccount)>,
);
impl<
	FungiblesMutateAdapter: xcm_executor::traits::TransactAsset,
	AccountId: Clone + Into<[u8; 32]>,
	ReceiverAccount: Get<AccountId>,
> xcm_builder::TakeRevenue
	for XcmFeesTo32ByteAccount<FungiblesMutateAdapter, AccountId, ReceiverAccount>
{
	fn take_revenue(revenue: xcm_executor::AssetsInHolding) {
		let receiver: Location =
			AccountId32 { network: None, id: ReceiverAccount::get().into() }.into();
		for holding in revenue.into_per_asset_holdings() {
			if let Err((_, e)) = FungiblesMutateAdapter::deposit_asset(holding, &receiver, None) {
				log::debug!(target: "xcm", "failed to deposit xcm fee revenue: {:?}", e);
			}
		}
	}
}

pub type Traders = (
	// for AJUN
	FixedRateOfFungible<
		NativePerSecond,
		XcmFeesTo32ByteAccount<LocalNativeTransactor, AccountId, TreasuryAccount>,
	>,
	// for AJUN for XCM from Karura, Bifrost, Moonriver
	FixedRateOfFungible<
		NativeAliasPerSecond,
		XcmFeesTo32ByteAccount<LocalNativeTransactor, AccountId, TreasuryAccount>,
	>,
	// for DOT aka RelayNative, which is a reserve asset registered in the `AssetRegistry`
	FixedRateOfFungible<
		RelayNativePerSecond,
		XcmFeesTo32ByteAccount<ReservedFungiblesTransactor, AccountId, TreasuryAccount>,
	>,
);

parameter_types! {
	pub const MaxAssetsIntoHolding: u32 = 64;
	pub NativePerSecond: (AssetId, u128,u128) = (Location::new(0,Here).into(), AJUN * 70, 0u128);
	pub NativeAliasPerSecond: (AssetId, u128,u128) = (Location::new(0,[AJUN_GENERAL_KEY]).into(), AJUN * 70, 0u128);
	// Raw DOT plancks per second of weight: 7e13 planck/s (DOT has 10 decimals), NOT 70 DOT.
	pub RelayNativePerSecond: (AssetId, u128,u128) = (Location::new(1,Here).into(), AJUN * 70, 0u128);
	// Weight for one XCM operation.
	pub UnitWeightCost: Weight = Weight::from_parts(1_000_000u64, DEFAULT_PROOF_SIZE);

	pub const AjunNative: AssetFilter = Wild(AllOf { fun: WildFungible, id: AssetId(Location::here()) });
	pub AssetHubTrustedTeleporter: (AssetFilter, Location) = (AjunNative::get(), AssetHubLocation::get());

	pub const RelayLocation: Location = Location::parent();
	pub RelayLocationFilter: AssetFilter = Wild(AllOf {
		fun: WildFungible,
		id: AssetId(RelayLocation::get()),
	});

	/// Dot from Asset Hub
	pub RelayChainNativeAssetFromAssetHub: (AssetFilter, Location) = (
		RelayLocationFilter::get(),
		AssetHubLocation::get()
	);
}

pub type TrustedTeleporters = (Case<AssetHubTrustedTeleporter>,);

// This is only the xcm config. XCMs transferring assets that are not
// registered in the AssetRegistry will fail: `ReserveAssetDeposited` mints the assets
// up front via the `AssetTransactor`, which fails with `AssetNotFound` for unregistered
// assets. Nothing is trapped here; the funds remain in this chain's sovereign account on
// the reserve chain.
type Reserves = (
	// Relay chain (DOT) from Asset Hub
	Case<RelayChainNativeAssetFromAssetHub>,
	// Assets for which the reserve is asset hub
	ReserveAssetsFrom<AssetHubLocation>,
);

/// The means for routing XCM messages which are not for local execution into the right message
/// queues.
pub type XcmRouter = (
	// Two routers - use UMP to communicate with the relay chain:
	cumulus_primitives_utility::ParentAsUmp<ParachainSystem, PolkadotXcm, ()>,
	// ..and XCMP to communicate with the sibling chains.
	XcmpQueue,
);

/// Means for transacting assets on this chain.
pub type AssetTransactors =
	(LocalNativeTransactor, ReservedFungiblesTransactor, LocalFungiblesTransactor);

pub struct SafeCallFilter;
impl Contains<RuntimeCall> for SafeCallFilter {
	fn contains(_call: &RuntimeCall) -> bool {
		// This is safe, as we prevent arbitrary xcm-transact executions.
		// For rationale, see:https://github.com/paritytech/polkadot/blob/19fdd197aff085f7f66e54942999fd536e7df475/runtime/kusama/src/xcm_config.rs#L171
		true
	}
}
pub struct XcmConfig;
impl xcm_executor::Config for XcmConfig {
	type RuntimeCall = RuntimeCall;
	type XcmSender = XcmRouter;
	type XcmEventEmitter = PolkadotXcm;
	// How to withdraw and deposit an asset.
	type AssetTransactor = AssetTransactors;
	type OriginConverter = XcmOriginToTransactDispatchOrigin;
	type IsReserve = Reserves;
	type IsTeleporter = TrustedTeleporters;
	type Aliasers = Nothing;
	type UniversalLocation = UniversalLocation;
	type Barrier = Barrier;
	type Weigher = FixedWeightBounds<UnitWeightCost, RuntimeCall, MaxInstructions>;
	type Trader = Traders;
	type ResponseHandler = PolkadotXcm;
	type AssetTrap = PolkadotXcm;
	type AssetLocker = ();
	type AssetExchanger = ();
	type SubscriptionService = PolkadotXcm;
	type PalletInstancesInfo = crate::AllPalletsWithSystem;
	type MaxAssetsIntoHolding = MaxAssetsIntoHolding;
	type FeeManager = ();
	type MessageExporter = ();
	type UniversalAliases = Nothing;
	type CallDispatcher = RuntimeCall;
	type SafeCallFilter = SafeCallFilter;
	type TransactionalProcessor = FrameTransactionalProcessor;
	type HrmpNewChannelOpenRequestHandler = ();
	type HrmpChannelAcceptedHandler = ();
	type HrmpChannelClosingHandler = ();
	type XcmRecorder = ();
}

// Converts a Signed Local Origin into a Location
pub type LocalOriginToLocation = SignedToAccountId32<RuntimeOrigin, AccountId, RelayNetwork>;

parameter_types! {
	pub const DepositPerItem: Balance = 10 * AJUN;
	pub const DepositPerByte: Balance = 10 * AJUN;
	pub const AuthorizeAliasHoldReason: RuntimeHoldReason =
		RuntimeHoldReason::PolkadotXcm(pallet_xcm::HoldReason::AuthorizeAlias);
}

impl pallet_xcm::Config for Runtime {
	type RuntimeEvent = RuntimeEvent;
	type Currency = Balances;
	type CurrencyMatcher = ();
	type AuthorizedAliasConsideration = HoldConsideration<
		AccountId,
		Balances,
		AuthorizeAliasHoldReason,
		LinearStoragePrice<DepositPerItem, DepositPerByte, Balance>,
	>;
	// Prohibit sending arbitrary XCMs from users of this chain
	type SendXcmOrigin = EnsureXcmOrigin<RuntimeOrigin, ()>;
	type XcmRouter = XcmRouter;
	// Allow any local origin in XCM execution.
	type ExecuteXcmOrigin = EnsureXcmOrigin<RuntimeOrigin, LocalOriginToLocation>;
	// Disable generic XCM execution. This does not affect Teleport or Reserve Transfer.
	type XcmExecuteFilter = Nothing;
	type XcmExecutor = XcmExecutor<XcmConfig>;
	type XcmTeleportFilter = OnlyTeleportNative;
	// Transfer are allowed
	type XcmReserveTransferFilter = Everything;
	type Weigher = FixedWeightBounds<UnitWeightCost, RuntimeCall, MaxInstructions>;
	type UniversalLocation = UniversalLocation;
	type RuntimeOrigin = RuntimeOrigin;
	type RuntimeCall = RuntimeCall;
	const VERSION_DISCOVERY_QUEUE_SIZE: u32 = 100;
	type AdvertisedXcmVersion = pallet_xcm::CurrentXcmVersion;
	type AdminOrigin = EnsureRoot<AccountId>;
	type TrustedLockers = ();
	type SovereignAccountOf = LocationToAccountId;
	type MaxLockers = ConstU32<8>;
	type MaxRemoteLockConsumers = ConstU32<0>;
	type RemoteLockConsumerIdentifier = ();
	type WeightInfo = weights::pallet_xcm::WeightInfo<Runtime>;
}

impl cumulus_pallet_xcm::Config for Runtime {
	type RuntimeEvent = RuntimeEvent;
	type XcmExecutor = XcmExecutor<XcmConfig>;
}

impl cumulus_pallet_xcmp_queue::Config for Runtime {
	type RuntimeEvent = RuntimeEvent;
	type ChannelInfo = ParachainSystem;
	type VersionWrapper = PolkadotXcm;
	// Enqueue XCMP messages from siblings for later processing.
	type XcmpQueue = TransformOrigin<MessageQueue, AggregateMessageOrigin, ParaId, ParaIdToSibling>;
	type MaxInboundSuspended = ConstU32<1_000>;
	type MaxActiveOutboundChannels = ConstU32<128>;
	// Most on-chain HRMP channels are configured to use 102400 bytes of max message size, so we
	// need to set the page size larger than that until we reduce the channel size on-chain.
	type MaxPageSize = ConstU32<{ 103 * 1024 }>;
	type ControllerOrigin = EnsureRoot<AccountId>;
	type ControllerOriginConverter = XcmOriginToTransactDispatchOrigin;
	type PriceForSiblingDelivery = NoPriceForMessageDelivery<ParaId>;
	type WeightInfo = weights::cumulus_pallet_xcmp_queue::WeightInfo<Runtime>;
}

/// Copied from moonbeam: https://github.com/PureStake/moonbeam/blob/095031d171b0c163e5649ee35acbc36eef681a82/primitives/xcm/src/ethereum_xcm.rs#L34
pub const DEFAULT_PROOF_SIZE: u64 = 1024;

parameter_types! {
	pub const BaseXcmWeight: Weight= Weight::from_parts(1_000_000u64, DEFAULT_PROOF_SIZE);
	pub const MaxAssetsForTransfer: usize = 2;
}

// What follows here are specialties only used for xToken reserve-transferring AJUN to Karura,
// Bifrost and Moonriver

// The min fee amount in fee asset is split into two parts:
//
// - fee asset sent to fee reserve chain = fee_amount - min_xcm_fee
// - fee asset sent to dest reserve chain = min_xcm_fee
// Check out for more information:
// https://github.com/open-web3-stack/open-runtime-module-library/tree/master/xtokens#transfer-multiple-currencies

parameter_type_with_key! {
	pub ParachainMinFee: |_location: Location| -> Option<u128> {
		None
	};
}

const fn ajun_general_key() -> Junction {
	const AJUN_KEY: [u8; 32] = *b"AJUN\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0";
	GeneralKey { length: 4, data: AJUN_KEY }
}
const AJUN_GENERAL_KEY: Junction = ajun_general_key();

/// Converts a CurrencyId into a Location, used by xtoken for XCMP.
pub struct CurrencyIdConvert;
impl Convert<CurrencyId, Option<Location>> for CurrencyIdConvert {
	fn convert(id: CurrencyId) -> Option<Location> {
		match id {
			CurrencyId::AJUN => Some(Location::new(
				1,
				[Parachain(ParachainInfo::parachain_id().into()), AJUN_GENERAL_KEY],
			)),
		}
	}
}

parameter_types! {
	pub SelfReserveAlias: Location = Location::new(
		0,
		[AJUN_GENERAL_KEY]
	);
	// This is how we are going to detect whether the asset is a Reserve asset
	pub SelfLocation: Location = Location::here();
	// We need this to be able to catch when someone is trying to execute a non-
	// cross-chain transfer in xtokens through the absolute path way
	pub SelfLocationAbsolute: Location = Location::new(
		1,
		Parachain(ParachainInfo::parachain_id().into())
	);

}

/// This struct offers uses RelativeReserveProvider to output relative views of Locations
/// However, additionally accepts a Location that aims at representing the chain part
/// (parent: 1, Parachain(paraId)) of the absolute representation of our chain.
/// If a token reserve matches against this absolute view, we return  Some(Location::here())
/// This helps users by preventing errors when they try to transfer a token through xtokens
/// to our chain (either inserting the relative or the absolute value).
pub struct AbsoluteAndRelativeReserve<AbsoluteLocation>(PhantomData<AbsoluteLocation>);
impl<AbsoluteLocation> Reserve for AbsoluteAndRelativeReserve<AbsoluteLocation>
where
	AbsoluteLocation: Get<Location>,
{
	fn reserve(asset: &Asset) -> Option<Location> {
		RelativeReserveProvider::reserve(asset).map(|relative_reserve| {
			if relative_reserve == AbsoluteLocation::get() {
				Location::here()
			} else {
				relative_reserve
			}
		})
	}
}

pub struct AccountIdToLocation;
impl Convert<AccountId, Location> for AccountIdToLocation {
	fn convert(account: AccountId) -> Location {
		[AccountId32 { network: None, id: account.into() }].into()
	}
}

impl orml_xcm::Config for Runtime {
	type SovereignOrigin = EnsureRoot<AccountId>;
}

impl orml_xtokens::Config for Runtime {
	type Balance = Balance;
	type CurrencyId = CurrencyId;
	type CurrencyIdConvert = CurrencyIdConvert;
	type AccountIdToLocation = AccountIdToLocation;
	type SelfLocation = SelfLocation;
	type MinXcmFee = ParachainMinFee;
	type XcmExecutor = XcmExecutor<XcmConfig>;
	type LocationsFilter = Everything;
	type Weigher = FixedWeightBounds<UnitWeightCost, RuntimeCall, MaxInstructions>;
	type BaseXcmWeight = BaseXcmWeight;
	type UniversalLocation = UniversalLocation;
	type MaxAssetsForTransfer = MaxAssetsForTransfer;
	type ReserveProvider = AbsoluteAndRelativeReserve<SelfLocationAbsolute>;
	type RateLimiter = ();
	type RateLimiterId = ();
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::{Runtime, RuntimeOrigin};
	use frame_support::traits::fungibles::Inspect;
	use sp_runtime::BuildStorage;
	use xcm_builder::TakeRevenue;
	use xcm_executor::traits::TransactAsset;

	const RELAY_ASSET_ID: u32 = 0;

	fn new_test_ext(min_balance: Balance) -> sp_io::TestExternalities {
		let storage = frame_system::GenesisConfig::<Runtime>::default().build_storage().unwrap();
		let mut ext = sp_io::TestExternalities::new(storage);
		ext.execute_with(|| {
			// Same setup as on Ajuna mainnet: DOT is asset 0, a reserve asset in the registry.
			let root = RuntimeOrigin::root();
			let admin = sp_runtime::MultiAddress::Id(TreasuryAccount::get());
			Assets::force_create(root.clone(), RELAY_ASSET_ID.into(), admin, true, min_balance)
				.unwrap();
			AssetRegistry::register_reserve_asset(root, RELAY_ASSET_ID, Location::parent())
				.unwrap();
		});
		ext
	}

	fn relay_fees_in_holding(amount: u128) -> xcm_executor::AssetsInHolding {
		let context = XcmContext::with_message_id([0; 32]);
		ReservedFungiblesTransactor::mint_asset(&(Location::parent(), amount).into(), &context)
			.expect("DOT is handled by the reserve transactor")
	}

	#[test]
	fn relay_native_xcm_fees_go_to_treasury() {
		new_test_ext(1).execute_with(|| {
			XcmFeesTo32ByteAccount::<ReservedFungiblesTransactor, AccountId, TreasuryAccount>::take_revenue(
				relay_fees_in_holding(1_000),
			);

			assert_eq!(Assets::balance(RELAY_ASSET_ID, TreasuryAccount::get()), 1_000);
			assert_eq!(Assets::total_issuance(RELAY_ASSET_ID), 1_000);
		});
	}

	#[test]
	fn relay_native_xcm_fees_below_min_balance_are_burnt_until_treasury_holds_dot() {
		new_test_ext(100).execute_with(|| {
			type FeesToTreasury =
				XcmFeesTo32ByteAccount<ReservedFungiblesTransactor, AccountId, TreasuryAccount>;

			// The treasury has no DOT account yet, dust cannot create it: burnt.
			FeesToTreasury::take_revenue(relay_fees_in_holding(50));
			assert_eq!(Assets::balance(RELAY_ASSET_ID, TreasuryAccount::get()), 0);
			assert_eq!(Assets::total_issuance(RELAY_ASSET_ID), 0);

			// Enough to create the account.
			FeesToTreasury::take_revenue(relay_fees_in_holding(100));
			assert_eq!(Assets::balance(RELAY_ASSET_ID, TreasuryAccount::get()), 100);

			// Now small amounts are deposited too.
			FeesToTreasury::take_revenue(relay_fees_in_holding(50));
			assert_eq!(Assets::balance(RELAY_ASSET_ID, TreasuryAccount::get()), 150);
			assert_eq!(Assets::total_issuance(RELAY_ASSET_ID), 150);
		});
	}

	#[test]
	fn undepositable_xcm_fees_are_burnt() {
		new_test_ext(1).execute_with(|| {
			// `LocalFungiblesTransactor` does not handle DOT (this was the fee config before), the
			// fees are dropped without changing the total issuance.
			XcmFeesTo32ByteAccount::<LocalFungiblesTransactor, AccountId, TreasuryAccount>::take_revenue(
				relay_fees_in_holding(1_000),
			);

			assert_eq!(Assets::balance(RELAY_ASSET_ID, TreasuryAccount::get()), 0);
			assert_eq!(Assets::total_issuance(RELAY_ASSET_ID), 0);
		});
	}
}
