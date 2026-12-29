// There is no login: this computer's person is always signed in.
const shouldQueryUserInfo = () => true;

export { shouldQueryUserInfo };

export function enableUserInfoQuery() {}
