const artifact = {
    "name": "IntegratedProviderReplaceKey",
    "kind": "HoudiniMutation",
    "hash": "8ebfe0c9466c464e5d41ca36bc26bb354151219421f17314c942dfabdbda9023",
    "raw": `mutation IntegratedProviderReplaceKey($apiKey: String!, $id: ID!) {
    integratedProviderReplaceKey(id: $id, apiKey: $apiKey) {
        node
        __typename
    }
}
`,

    "rootType": "Mutation",
    "stripVariables": [] as Array<string>,

    "selection": {
        "fields": {
            "integratedProviderReplaceKey": {
                "type": "BooleanPayload",
                "keyRaw": "integratedProviderReplaceKey(id: $id, apiKey: $apiKey)",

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
            "id": "ID",
            "apiKey": "String",
        },

        "types": {},

        "defaults": {},

        "runtimeScalars": {},
    },

} as const

export default artifact

export type IntegratedProviderReplaceKey = {
	readonly "input": IntegratedProviderReplaceKey$input;
	readonly "result": IntegratedProviderReplaceKey$result;
};

export type IntegratedProviderReplaceKey$result = {
	readonly integratedProviderReplaceKey: {
		readonly node: boolean;
	};
};

export type IntegratedProviderReplaceKey$input = {
	id: string;
	apiKey: string;
};

export type IntegratedProviderReplaceKey$optimistic = {
	readonly integratedProviderReplaceKey?: {
		readonly node?: boolean;
	};
};

export type IntegratedProviderReplaceKey$unmasked = {
	readonly integratedProviderReplaceKey: {
		readonly node: boolean;
		readonly __typename: "BooleanPayload";
	};
};

export type IntegratedProviderReplaceKey$artifact = typeof artifact

"HoudiniHash=8ebfe0c9466c464e5d41ca36bc26bb354151219421f17314c942dfabdbda9023"
