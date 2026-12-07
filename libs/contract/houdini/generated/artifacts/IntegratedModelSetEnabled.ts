const artifact = {
    "name": "IntegratedModelSetEnabled",
    "kind": "HoudiniMutation",
    "hash": "cc4178e6d0c255c19e32933fe0f72ce946b8249aabb163c6d662ad3774d95bcf",
    "raw": `mutation IntegratedModelSetEnabled($enabled: Boolean!, $modelId: ID!, $providerId: ID!) {
    integratedModelSetEnabled(providerId: $providerId, modelId: $modelId, enabled: $enabled) {
        node
        __typename
    }
}
`,

    "rootType": "Mutation",
    "stripVariables": [] as Array<string>,

    "selection": {
        "fields": {
            "integratedModelSetEnabled": {
                "type": "BooleanPayload",
                "keyRaw": "integratedModelSetEnabled(providerId: $providerId, modelId: $modelId, enabled: $enabled)",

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
            "providerId": "ID",
            "modelId": "ID",
            "enabled": "Boolean",
        },

        "types": {},

        "defaults": {},

        "runtimeScalars": {},
    },

} as const

export default artifact

export type IntegratedModelSetEnabled = {
	readonly "input": IntegratedModelSetEnabled$input;
	readonly "result": IntegratedModelSetEnabled$result;
};

export type IntegratedModelSetEnabled$result = {
	readonly integratedModelSetEnabled: {
		readonly node: boolean;
	};
};

export type IntegratedModelSetEnabled$input = {
	providerId: string;
	modelId: string;
	enabled: boolean;
};

export type IntegratedModelSetEnabled$optimistic = {
	readonly integratedModelSetEnabled?: {
		readonly node?: boolean;
	};
};

export type IntegratedModelSetEnabled$unmasked = {
	readonly integratedModelSetEnabled: {
		readonly node: boolean;
		readonly __typename: "BooleanPayload";
	};
};

export type IntegratedModelSetEnabled$artifact = typeof artifact

"HoudiniHash=cc4178e6d0c255c19e32933fe0f72ce946b8249aabb163c6d662ad3774d95bcf"
