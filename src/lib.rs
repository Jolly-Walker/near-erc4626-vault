mod mul_div;

use near_sdk::borsh::{self, BorshDeserialize, BorshSerialize};
use near_sdk::{
    env, near_bindgen, AccountId, Gas, NearToken, PanicOnDefault, Promise, PromiseOrValue, PromiseResult
};
use near_sdk::json_types::U128;
use near_contract_standards::fungible_token::{
    core::FungibleTokenCore,
    core_impl::FungibleToken,
    metadata::{FungibleTokenMetadata, FungibleTokenMetadataProvider, FT_METADATA_SPEC},
};
use near_contract_standards::storage_management::StorageManagement;
use near_contract_standards::fungible_token::FungibleTokenResolver;
use crate::mul_div::{mul_div, Rounding};

const GAS_FOR_FT_TRANSFER: Gas = Gas::from_tgas(30);
const NO_DEPOSIT: NearToken = NearToken::from_yoctonear(0);

#[near_bindgen]
#[derive(BorshDeserialize, BorshSerialize, PanicOnDefault)]
pub struct ERC4626Vault {
    /// Shares token (vault shares)
    pub token: FungibleToken,

    /// Metadata for the shares token
    metadata: FungibleTokenMetadata,

    /// Underlying asset token (NEP-141)
    asset: AccountId,

    /// Total assets under management
    total_assets_internal: u128,

    /// Owner
    owner: AccountId,

    /// Pause flags
    deposits_paused: bool,
    withdrawals_paused: bool,
}

#[near_bindgen]
impl ERC4626Vault {
    #[init]
    pub fn new(
        asset: AccountId,
        name: String,
        symbol: String,
        decimals: u8,
        icon: Option<String>,
    ) -> Self {
        Self {
            token: FungibleToken::new(b"s"), // Use "s" as storage prefix
            metadata: FungibleTokenMetadata {
                spec: FT_METADATA_SPEC.to_string(),
                name,
                symbol,
                icon,
                reference: None,
                reference_hash: None,
                decimals,
            },
            asset,
            total_assets_internal: 0,
            owner: env::predecessor_account_id(),
            deposits_paused: false,
            withdrawals_paused: false,
        }
    }

    /// Returns the underlying asset address
    pub fn asset(&self) -> AccountId {
        self.asset.clone()
    }

    /// Total managed assets
    pub fn total_assets(&self) -> U128 {
        self.total_assets_internal.into()
    }

    pub fn convert_to_shares(&self, assets: U128) -> U128 {
        U128(self.convert_to_shares_internal(assets.0, Rounding::Down))
    }

    pub fn convert_to_assets(&self, shares: U128) -> U128 {
        U128(self.convert_to_assets_internal(shares.0, Rounding::Down))
    }

    /// Max deposit
    pub fn max_deposit(&self, _receiver: AccountId) -> U128 {
        if self.deposits_paused {
            U128(0)
        } else {
            U128(u128::MAX)
        }
    }

    /// Max withdraw
    pub fn max_withdraw(&self, owner: AccountId) -> U128 {
        if self.withdrawals_paused {
            return U128(0);
        }
        self.convert_to_assets(U128(self.token.ft_balance_of(owner).0))
    }

    /// Deposit flow
    #[payable]
    pub fn deposit(&mut self, assets: U128, receiver: AccountId) -> Promise {
        assert!(!self.deposits_paused, "Deposits are paused");

        let shares = self.convert_to_shares(assets).0;
        self.internal_transfer_assets_from_user(assets, "deposit".to_string(), receiver, shares)
    }

    /// Redeem flow
    pub fn redeem(&mut self, shares: U128, receiver: AccountId, owner: AccountId) -> Promise {
        assert!(!self.withdrawals_paused, "Withdrawals are paused");
        assert_eq!(env::predecessor_account_id(), owner, "Only owner can redeem");

        let assets = self.convert_to_assets(shares).0;
        self.token.internal_withdraw(&owner, shares.0);
        self.total_assets_internal -= assets;

        self.internal_transfer_assets_to_user(receiver, assets)
    }

    // ========= Internal Helpers =========

    fn internal_transfer_assets_from_user(
        &self,
        assets: U128,
        msg: String,
        receiver: AccountId,
        shares: u128,
    ) -> Promise {
        Promise::new(self.asset.clone()).function_call(
            "ft_transfer_call".to_string(),
            format!(
                r#"{{"receiver_id": "{}", "amount": "{}", "msg": "{}"}}"#,
                env::current_account_id(),
                assets.0,
                msg
            )
            .into_bytes(),
            NearToken::from_yoctonear(1),
            GAS_FOR_FT_TRANSFER,
        )
        .then(Promise::new(env::current_account_id()).function_call(
            "on_ft_receive_callback".to_string(),
            format!(
                r#"{{"receiver": "{}", "shares": "{}"}}"#,
                receiver, shares
            )
            .into_bytes(),
            NO_DEPOSIT,
            GAS_FOR_FT_TRANSFER,
        ))
    }

    fn internal_transfer_assets_to_user(&self, receiver_id: AccountId, amount: u128) -> Promise {
        Promise::new(self.asset.clone()).function_call(
            "ft_transfer".to_string(),
            format!(
                r#"{{"receiver_id": "{}", "amount": "{}"}}"#,
                receiver_id, amount
            )
            .into_bytes(),
            NearToken::from_yoctonear(1),
            GAS_FOR_FT_TRANSFER,
        )
    }

    fn convert_to_shares_internal(&self, assets: u128, rounding: Rounding) -> u128 {
        let total_supply = self.token.ft_total_supply().0;
        let total_assets = self.total_assets_internal;

        // Equivalent to 10 ** decimals_offset
        let decimals_offset = 0u32; // ERC4626 default offset = 0
        let supply_adj = total_supply + 10u128.pow(decimals_offset);
        let assets_adj = total_assets + 1;

        mul_div(assets, supply_adj, assets_adj, rounding)
    }

    fn convert_to_assets_internal(&self, shares: u128, rounding: Rounding) -> u128 {
        let total_supply = self.token.ft_total_supply().0;
        let total_assets = self.total_assets_internal;

        let decimals_offset = 0u32;
        let supply_adj = total_supply + 10u128.pow(decimals_offset);
        let assets_adj = total_assets + 1;

        mul_div(shares, assets_adj, supply_adj, rounding)
    }

    // ========= Callback =========

    #[private]
    pub fn on_ft_receive_callback(&mut self, receiver: AccountId, shares: U128) -> bool {
        if let PromiseResult::Successful(_) = env::promise_result(0) {
            self.token.internal_deposit(&receiver, shares.0);
            self.total_assets_internal +=
                self.convert_to_assets(U128(shares.0)).0;
            true
        } else {
            false
        }
    }

    // ========= Owner Functions =========
    pub fn set_deposits_paused(&mut self, paused: bool) {
        assert_eq!(env::predecessor_account_id(), self.owner, "Only owner");
        self.deposits_paused = paused;
    }

    pub fn set_withdrawals_paused(&mut self, paused: bool) {
        assert_eq!(env::predecessor_account_id(), self.owner, "Only owner");
        self.withdrawals_paused = paused;
    }

    // ========= Owner Functions =========
        pub fn ft_on_transfer(
        &mut self,
        sender_id: AccountId,
        amount: U128,
        msg: String,
    ) -> U128 {
        assert_eq!(
            env::predecessor_account_id(),
            self.asset,
            "Only the underlying asset can be deposited"
        );

        // Convert assets to shares
        let shares = self.convert_to_shares(amount).0;

        // Mint vault shares to the sender
        self.token.internal_deposit(&sender_id, shares);

        // Increase total assets
        self.total_assets_internal += amount.0;

        // Accept all tokens (return 0)
        0.into()
    }
}

#[near_bindgen]
impl FungibleTokenCore for ERC4626Vault {
    #[payable]
    fn ft_transfer(&mut self, receiver_id: AccountId, amount: U128, memo: Option<String>) {
        self.token.ft_transfer(receiver_id, amount, memo)
    }

    #[payable]
    fn ft_transfer_call(
        &mut self,
        receiver_id: AccountId,
        amount: U128,
        memo: Option<String>,
        msg: String,
    ) -> PromiseOrValue<U128> {
        self.token.ft_transfer_call(receiver_id, amount, memo, msg)
    }

    fn ft_total_supply(&self) -> U128 {
        self.token.ft_total_supply()
    }

    fn ft_balance_of(&self, account_id: AccountId) -> U128 {
        self.token.ft_balance_of(account_id)
    }
}

#[near_bindgen]
impl FungibleTokenResolver for ERC4626Vault {
    #[private]
    fn ft_resolve_transfer(
        &mut self,
        sender_id: AccountId,
        receiver_id: AccountId,
        amount: U128,
    ) -> U128 {
        self.token.ft_resolve_transfer(sender_id, receiver_id, amount)
    }
}

#[near_bindgen]
impl StorageManagement for ERC4626Vault {
    #[payable]
    fn storage_deposit(
        &mut self,
        account_id: Option<AccountId>,
        registration_only: Option<bool>,
    ) -> near_contract_standards::storage_management::StorageBalance {
        self.token.storage_deposit(account_id, registration_only)
    }

    #[payable]
    fn storage_withdraw(
        &mut self,
        amount: Option<NearToken>,
    ) -> near_contract_standards::storage_management::StorageBalance {
        self.token.storage_withdraw(amount)
    }

    // fn storage_minimum_balance(&self) -> U128 {
    //     self.token.storage_minimum_balance()
    // }

    fn storage_balance_bounds(
        &self,
    ) -> near_contract_standards::storage_management::StorageBalanceBounds {
        self.token.storage_balance_bounds()
    }

    fn storage_balance_of(
        &self,
        account_id: AccountId,
    ) -> Option<near_contract_standards::storage_management::StorageBalance> {
        self.token.storage_balance_of(account_id)
    }

    #[payable]
    fn storage_unregister(&mut self, force: Option<bool>) -> bool {
        self.token.storage_unregister(force)
    }
}

#[near_bindgen]
impl FungibleTokenMetadataProvider for ERC4626Vault {
    fn ft_metadata(&self) -> FungibleTokenMetadata {
        self.metadata.clone()
    }
}
