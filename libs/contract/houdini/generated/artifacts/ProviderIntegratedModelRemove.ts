const artifact = {
    "name": "ProviderIntegratedModelRemove",
    "kind": "HoudiniMutation",
    "hash": "bfbf9ce704893daf482b6dea520fd1f11667361bc6c86d18491b9dfec44a5f09",
    "raw": `mutation ProviderIntegratedModelRemove($integratedModelId: ID!, $integratedProviderId: ID!) {
    integratedModelRemove(integratedProviderId: $integratedProviderId, integratedModelId: $integratedModelId) {
        node
        __typename
    }
}
`,

    "rootType": "Mutation",
    "stripVariables": [] as Array<string>,

    "selection": {
        "fields": {
            "integratedModelRemove": {
                "type": "BooleanPayload",
                "keyRaw": "integratedModelRemove(integratedProviderId: $integratedProviderId, integratedModelId: $integratedModelId)",

                "selection": {
                    "fields": {
                        "node": {
                            "type": "Boolean",
                            "keyRaw": "node",
                            "visible": true,
                        },

                        "__typename": {
                            "type": "String",
                            "keyRaw": "__typename",
                        },
                    },
                },

                "visible": true,
            },
        },
    },

    "pluginData": {},

    "input": {
        "fields": {
            "integratedProviderId": "ID",
            "integratedModelId": "ID",
        },

        "types": {},

        "defaults": {},

        "runtimeScalars": {},
    },

} as const

export default artifact

export type ProviderIntegratedModelRemove = {
	readonly "input": ProviderIntegratedModelRemove$input;
	readonly "result": ProviderIntegratedModelRemove$result;
};

export type ProviderIntegratedModelRemove$result = {
	readonly integratedModelRemove: {
		readonly node: boolean;
	};
};

export type ProviderIntegratedModelRemove$input = {
	integratedProviderId: string;
	integratedModelId: string;
};

export type ProviderIntegratedModelRemove$optimistic = {
	readonly integratedModelRemove?: {
		readonly node?: boolean;
	};
};

export type ProviderIntegratedModelRemove$unmasked = {
	readonly integratedModelRemove: {
		readonly node: boolean;
		readonly __typename: "BooleanPayload";
	};
};

export type ProviderIntegratedModelRemove$artifact = typeof artifact

"HoudiniHash=bfbf9ce704893daf482b6dea520fd1f11667361bc6c86d18491b9dfec44a5f09"
